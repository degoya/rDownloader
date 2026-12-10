//! The sink's bounds (RD-1560-03) and the checkpoint cap (RD-1560-10), asked of a real
//! transfer store rather than of a component.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::{
    PluginLimits, SandboxEngine,
    runtime::PluginStoreState,
    transfer::{
        TransferState, TransferTarget,
        exports::rdownloader::plugin::transfer::TransferEnd,
        rdownloader::plugin::sink::Host as _,
        state::{MAX_CHECKPOINT_BYTES, outcome},
    },
};

struct Attempt {
    store: wasmtime::Store<PluginStoreState>,
    part: std::path::PathBuf,
    _directory: tempfile::TempDir,
}

impl Attempt {
    async fn new(committed: u64, total: Option<u64>) -> Self {
        let directory = tempfile::tempdir().expect("tempdir");
        let part = directory.path().join("download.part");
        let state = TransferState::new(
            TransferTarget {
                part: rd_files::PartFile::open(part.clone(), None)
                    .await
                    .expect("part file"),
                committed,
                total,
            },
            CancellationToken::new(),
            rd_limits::ScopedLimiter::unlimited(),
            None,
            Arc::new(rd_http::tls_client_config(&[]).expect("tls")),
            Arc::new(|_, _| {}),
        );
        let store = SandboxEngine::new(PluginLimits::default())
            .expect("sandbox")
            .create_transfer_store(state)
            .expect("store");
        Self {
            store,
            part,
            _directory: directory,
        }
    }

    async fn write(&mut self, offset: u64, bytes: &[u8]) -> Result<(), Option<String>> {
        self.store
            .data_mut()
            .write_at(offset, bytes.to_vec())
            .await
            .map_err(|failure| failure.code)
    }

    fn state(&self) -> &TransferState {
        self.store.data().transfer.as_ref().expect("transfer state")
    }

    fn end(&self, end: TransferEnd) -> Result<u64, Option<String>> {
        outcome(self.state(), end)
            .map(|done| match done {
                crate::TransferOutcome::Complete { committed, .. }
                | crate::TransferOutcome::Stopped { committed, .. } => committed,
            })
            .map_err(|failure| failure.code)
    }

    async fn on_disk(&self) -> u64 {
        rd_files::existing_bytes(&self.part).await
    }
}

const OUT_OF_RANGE: &str = "plugin.sink_write_out_of_range";

/// One byte at the end of the file used to raise the high-water mark to the whole size, and a
/// completion then promoted a file of zeros. The write is refused, and so is the completion.
#[tokio::test]
async fn one_byte_at_the_end_then_complete_ends_in_failure() {
    let mut attempt = Attempt::new(0, Some(10)).await;

    assert_eq!(
        attempt.write(9, b"x").await,
        Err(Some(OUT_OF_RANGE.to_owned()))
    );
    assert_eq!(attempt.state().committed(), 0, "nothing was accepted");
    assert_eq!(attempt.on_disk().await, 0, "nothing reached the disk");
    assert_eq!(
        attempt.end(TransferEnd::Complete(None)),
        Err(Some(OUT_OF_RANGE.to_owned())),
        "a completion after a refused write is no completion"
    );
}

/// A write that reaches past the total the probe reported is a different file.
#[tokio::test]
async fn a_write_past_the_total_is_refused() {
    let mut attempt = Attempt::new(0, Some(4)).await;

    assert_eq!(
        attempt.write(0, b"12345").await,
        Err(Some(OUT_OF_RANGE.to_owned()))
    );
    assert_eq!(attempt.on_disk().await, 0);
    assert_eq!(
        attempt.write(u64::MAX, b"x").await,
        Err(Some(OUT_OF_RANGE.to_owned())),
        "an end that overflows is past every total"
    );
}

/// Progress may name a total the probe did not know, never move one it did.
#[tokio::test]
async fn progress_cannot_widen_a_probed_total() {
    let mut attempt = Attempt::new(0, Some(4)).await;
    attempt.store.data_mut().progress(0, Some(100)).await;

    assert_eq!(
        attempt.write(0, b"12345").await,
        Err(Some(OUT_OF_RANGE.to_owned()))
    );
}

/// The ordinary shapes still pass: a gap-free sequence, a repeated chunk, an unknown total,
/// and a resumed attempt continuing at what is already on disk.
#[tokio::test]
async fn contiguous_writes_and_repeated_chunks_are_accepted() {
    let mut attempt = Attempt::new(0, Some(6)).await;
    attempt.write(0, b"abc").await.expect("first chunk");
    attempt.write(1, b"bc").await.expect("a repeated chunk");
    attempt.write(3, b"def").await.expect("the rest");
    assert_eq!(attempt.end(TransferEnd::Complete(None)), Ok(6));
    assert_eq!(attempt.on_disk().await, 6);

    let mut unknown = Attempt::new(0, None).await;
    unknown.write(0, b"abc").await.expect("no total to exceed");
    assert_eq!(
        unknown.write(4, b"x").await,
        Err(Some(OUT_OF_RANGE.to_owned())),
        "a gap is a gap without a total too"
    );

    let mut resumed = Attempt::new(3, Some(6)).await;
    resumed
        .write(3, b"def")
        .await
        .expect("continues at committed");
}

/// The checkpoint is stored in the queue row, so its size is the host's to bound.
#[tokio::test]
async fn a_checkpoint_past_its_cap_is_refused() {
    let attempt = Attempt::new(0, None).await;

    assert_eq!(
        attempt.end(TransferEnd::Stopped(vec![0; MAX_CHECKPOINT_BYTES])),
        Ok(0)
    );
    let refused = Some("plugin.checkpoint_too_large".to_owned());
    assert_eq!(
        attempt.end(TransferEnd::Stopped(vec![0; MAX_CHECKPOINT_BYTES + 1])),
        Err(refused.clone())
    );
    assert_eq!(
        attempt.end(TransferEnd::Complete(Some(vec![
            0;
            MAX_CHECKPOINT_BYTES + 1
        ]))),
        Err(refused)
    );
}
