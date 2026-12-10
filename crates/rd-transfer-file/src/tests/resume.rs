//! Where a continued transfer starts: the row's checkpoint, the one length known to be on the
//! disk, never the part file's length past it (RD-1560-18).

use std::time::Duration;

use rd_scheduler::RunOutcome;
use tokio::io::AsyncWriteExt;

use super::{Fixture, Resume, Staging, TransferEnd, part_with};

const MIB: usize = 1024 * 1024;

/// A payload without a zero byte in it, so a hole of zeros cannot match it by chance.
fn payload(bytes: usize) -> Vec<u8> {
    (0..bytes).map(|index| (index % 251 + 1) as u8).collect()
}

/// Streams `source` behind what `staging` continues from, the way a runner positions the
/// remote file at [`Staging::committed`].
async fn stream_rest(
    staging: &Staging<'_>,
    payload: &[u8],
    sink: &mut tokio::fs::File,
) -> anyhow::Result<TransferEnd> {
    let mut rest: &[u8] = &payload[usize::try_from(staging.committed()).expect("fits")..];
    staging
        .stream(
            &mut rest,
            sink,
            &rd_limits::ScopedLimiter::unlimited(),
            &tokio_util::sync::CancellationToken::new(),
            Duration::from_secs(30),
        )
        .await
}

/// After a power cut a file system can keep a part file's length while its tail never reached
/// the disk and reads back as zeros. The row names the last synced bytes, so the next run cuts
/// the file back to them and fetches the rest again; continuing at the length published the
/// zeros inside a file of the right size.
#[tokio::test]
async fn zeros_behind_the_checkpoint_are_cut_off_and_the_file_comes_out_whole() {
    let fixture = Fixture::start().await;
    let payload = payload(3 * MIB);
    let size = payload.len() as u64;

    let first = fixture.staging(size).await;
    assert!(matches!(
        first.plan_resume(None).await.expect("plan"),
        Resume::Fresh
    ));
    // What the first run left: one synced megabyte the row names, and the megabyte behind it
    // that only its length survived.
    let mut sink = part_with(&first, &payload[..MIB]).await;
    sink.write_all(&vec![0_u8; MIB]).await.expect("zeros");
    sink.sync_all().await.expect("sync");
    drop(sink);
    fixture.checkpoint(MIB as u64, size).await;

    let second = fixture.staging(size).await;
    assert_eq!(second.committed(), MIB as u64);
    assert_eq!(
        rd_files::existing_bytes(&fixture.part_path).await,
        MIB as u64
    );
    assert!(matches!(
        second.plan_resume(None).await.expect("plan"),
        Resume::Continue
    ));
    let mut sink = second.open_part().await.expect("open");
    let end = stream_rest(&second, &payload, &mut sink)
        .await
        .expect("stream");
    let outcome = second.finish(sink, end).await.expect("finish");
    assert!(
        matches!(outcome, RunOutcome::Completed { .. }),
        "{outcome:?}"
    );
    assert_eq!(
        tokio::fs::read(fixture.final_path()).await.expect("final"),
        payload
    );
}

/// A row ahead of its part file - a file that lost its tail or is gone - is taken back to what
/// the disk holds, so it claims nothing and a fresh start is not refused.
#[tokio::test]
async fn a_row_ahead_of_its_part_file_is_taken_back_to_it() {
    let fixture = Fixture::start().await;
    let fresh = fixture.staging(1000).await;
    assert!(matches!(
        fresh.plan_resume(None).await.expect("plan"),
        Resume::Fresh
    ));
    fixture.checkpoint(600, 1000).await;

    let staging = fixture.staging(1000).await;
    assert_eq!(staging.committed(), 0);
    let row = fixture
        .database
        .get_download(fixture.file.id)
        .await
        .expect("read")
        .expect("row");
    assert_eq!(row.committed_bytes.get(), 0);
    assert!(matches!(
        staging.plan_resume(None).await.expect("plan"),
        Resume::Fresh
    ));
}

/// Axis A of the recovery matrix for `transfer_file.before_progress_recorded` (TR-17): bytes
/// synced to the part file but not yet in the row. The next run cuts the part file back to the
/// row's checkpoint and fetches the rest again; the finished file is the source byte for byte.
#[cfg(feature = "failpoints")]
#[tokio::test]
async fn a_crash_before_the_progress_is_recorded_resumes_at_the_checkpoint() {
    // Two checkpoints' worth and a tail, so the crash falls on the second one, behind a first
    // the row already holds.
    let fixture = Fixture::start().await;
    let payload = payload(17 * MIB + 4321);
    let size = payload.len() as u64;

    // An earlier run that recorded its first checkpoint, 8 MiB, and was stopped a little later.
    let earlier = fixture.staging(size).await;
    assert!(matches!(
        earlier.plan_resume(None).await.expect("plan"),
        Resume::Fresh
    ));
    let mut sink = earlier.open_part().await.expect("open");
    let mut head: &[u8] = &payload[..8 * MIB + 1000];
    earlier
        .stream(
            &mut head,
            &mut sink,
            &rd_limits::ScopedLimiter::unlimited(),
            &tokio_util::sync::CancellationToken::new(),
            Duration::from_secs(30),
        )
        .await
        .expect("first stream");
    drop(sink);

    let first = fixture.staging(size).await;
    let first_checkpoint = first.committed();
    assert!(
        first_checkpoint > 0 && first_checkpoint < size,
        "{first_checkpoint}"
    );
    assert!(matches!(
        first.plan_resume(None).await.expect("plan"),
        Resume::Continue
    ));
    let mut sink = first.open_part().await.expect("open");
    let guard = rd_core::failpoint::FailpointGuard::once("transfer_file.before_progress_recorded");
    assert!(
        stream_rest(&first, &payload, &mut sink).await.is_err(),
        "the crash point did not stop the transfer"
    );
    assert!(guard.fired(), "the crash point was never reached");
    drop(guard);
    drop(sink);

    // The state a restart finds, asserted rather than assumed: the row knows less than the
    // part file holds (invariant 1 is about the row, and it claims nothing unsynced).
    let on_disk = rd_files::existing_bytes(&fixture.part_path).await;
    let row = fixture
        .database
        .get_download(fixture.file.id)
        .await
        .expect("read")
        .expect("row");
    let checkpoint = row.committed_bytes.get();
    assert!(
        0 < checkpoint && checkpoint < on_disk && on_disk < size,
        "row {checkpoint}, {on_disk} of {size} bytes on disk"
    );

    let second = fixture.staging(size).await;
    assert_eq!(second.committed(), checkpoint);
    assert_eq!(
        rd_files::existing_bytes(&fixture.part_path).await,
        checkpoint
    );
    assert!(matches!(
        second.plan_resume(None).await.expect("plan"),
        Resume::Continue
    ));
    let mut sink = second.open_part().await.expect("open");
    let end = stream_rest(&second, &payload, &mut sink)
        .await
        .expect("stream");
    let outcome = second.finish(sink, end).await.expect("finish");
    assert!(
        matches!(outcome, RunOutcome::Completed { .. }),
        "{outcome:?}"
    );
    // Invariants 2 and 3: nothing before the checkpoint was rewritten, and the file is the
    // source byte for byte. Invariant 4: no part file is left.
    assert_eq!(
        tokio::fs::read(fixture.final_path()).await.expect("final"),
        payload
    );
    assert!(!fixture.part_path.exists());
}
