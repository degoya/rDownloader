//! A connection that breaks while bytes arrive (RD-1650-18): what arrived is on the disk and in
//! the row before the error goes on, and the next attempt continues there.

use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use rd_scheduler::RunOutcome;
use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};

use super::{Fixture, LABELS, Resume, Staging, TransferEnd};

const MIB: usize = 1024 * 1024;
/// When the server says the file was changed last.
const DATE: &str = "2026-01-01T12:00:00+00:00";

/// What a connection does once its bytes are through.
#[derive(Clone, Copy)]
enum Then {
    Breaks,
    FallsSilent,
}

impl AsyncRead for Then {
    fn poll_read(
        self: Pin<&mut Self>,
        _context: &mut Context<'_>,
        _buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match *self {
            Self::Breaks => Poll::Ready(Err(io::Error::from(io::ErrorKind::ConnectionReset))),
            Self::FallsSilent => Poll::Pending,
        }
    }
}

fn payload(bytes: usize) -> Vec<u8> {
    (0..bytes).map(|index| (index % 251 + 1) as u8).collect()
}

/// Streams `arrives` and then does what `then` says.
async fn stream(
    staging: &Staging<'_>,
    sink: &mut tokio::fs::File,
    arrives: &[u8],
    then: Then,
    read_timeout: Duration,
) -> anyhow::Result<TransferEnd> {
    staging
        .stream(
            &mut arrives.chain(then),
            sink,
            &rd_limits::ScopedLimiter::unlimited(),
            &tokio_util::sync::CancellationToken::new(),
            read_timeout,
        )
        .await
}

async fn recorded(fixture: &Fixture) -> u64 {
    fixture
        .database
        .get_download(fixture.file.id)
        .await
        .expect("read")
        .expect("row")
        .committed_bytes
        .get()
}

/// Every attempt breaks after one mebibyte, far below a checkpoint's worth, and starts where the
/// one before it stopped, until the file is whole.
#[tokio::test]
async fn each_attempt_goes_on_where_the_broken_one_stopped() {
    let fixture = Fixture::start().await;
    let payload = payload(3 * MIB + 4321);
    let size = payload.len() as u64;
    for attempt in 0..3 {
        let staging = fixture.staging(size).await;
        assert_eq!(staging.committed(), (attempt * MIB) as u64);
        let resume = staging
            .plan_resume(Some(DATE.to_owned()))
            .await
            .expect("plan");
        assert_eq!(matches!(resume, Resume::Fresh), attempt == 0);
        assert_eq!(matches!(resume, Resume::Continue), attempt > 0);
        let mut sink = staging.open_part().await.expect("open");
        let arrives = &payload[attempt * MIB..(attempt + 1) * MIB];
        let broken = stream(
            &staging,
            &mut sink,
            arrives,
            Then::Breaks,
            Duration::from_secs(60),
        )
        .await;
        assert!(broken.is_err(), "the broken connection was reported");
        assert_eq!(recorded(&fixture).await, ((attempt + 1) * MIB) as u64);
    }

    let staging = fixture.staging(size).await;
    let mut sink = staging.open_part().await.expect("open");
    let mut rest = &payload[3 * MIB..];
    let end = staging
        .stream(
            &mut rest,
            &mut sink,
            &rd_limits::ScopedLimiter::unlimited(),
            &tokio_util::sync::CancellationToken::new(),
            Duration::from_secs(60),
        )
        .await
        .expect("the last piece");
    let outcome = staging.finish(sink, end).await.expect("finish");
    assert!(matches!(outcome, RunOutcome::Fetched { .. }), "{outcome:?}");
    let written = tokio::fs::read(&fixture.part_path).await.expect("part");
    assert!(written == payload, "{} bytes arrived", written.len());
}

/// Neither a date nor a checksum: the size alone does not say that it is the same file. With a
/// checksum, which is checked at the end, the transfer goes on.
#[tokio::test]
async fn what_nothing_confirms_starts_over() {
    for checksum in [false, true] {
        let mut fixture = Fixture::start().await;
        fixture.file.expected_checksum = checksum.then(|| rd_core::ExpectedChecksum {
            algorithm: rd_core::ChecksumAlgorithm::Sha256,
            value: "00".repeat(32),
        });
        let size = 2 * MIB as u64;
        let first = fixture.staging(size).await;
        assert!(matches!(
            first.plan_resume(None).await.expect("plan"),
            Resume::Fresh
        ));
        let mut sink = first.open_part().await.expect("open");
        let broken = stream(
            &first,
            &mut sink,
            &payload(MIB),
            Then::Breaks,
            Duration::from_secs(60),
        )
        .await;
        assert!(broken.is_err());
        drop(sink);

        let second = fixture.staging(size).await;
        assert!(second.only_kept());
        let resume = second.plan_resume(None).await.expect("plan");
        assert_eq!(matches!(resume, Resume::Continue), checksum);
        assert_eq!(matches!(resume, Resume::Fresh), !checksum);
        let expected = if checksum { MIB as u64 } else { 0 };
        assert_eq!(second.committed(), expected);
        assert_eq!(recorded(&fixture).await, expected);
        assert_eq!(rd_files::existing_bytes(&fixture.part_path).await, expected);
    }
}

/// An ordinary checkpoint goes on by its size, as it always did.
#[tokio::test]
async fn a_checkpoint_goes_on_without_a_date() {
    let fixture = Fixture::start().await;
    let first = fixture.staging(2000).await;
    first.plan_resume(None).await.expect("plan");
    let sink = super::part_with(&first, &payload(1000)).await;
    sink.sync_all().await.expect("sync");
    fixture.checkpoint(1000, 2000).await;
    let second = fixture.staging(2000).await;
    assert!(matches!(
        second.plan_resume(None).await.expect("plan"),
        Resume::Continue
    ));
}

/// A source that stops sending without closing keeps what it sent as well.
#[tokio::test]
async fn a_source_that_falls_silent_keeps_what_it_sent() {
    let fixture = Fixture::start().await;
    let payload = payload(MIB);
    let staging = fixture.staging(2 * MIB as u64).await;
    let mut sink = staging.open_part().await.expect("open");
    let error = stream(
        &staging,
        &mut sink,
        &payload,
        Then::FallsSilent,
        Duration::from_millis(500),
    )
    .await
    .err()
    .expect("the silence was reported");
    assert_eq!(error.to_string(), LABELS.stalled);
    assert_eq!(recorded(&fixture).await, MIB as u64);
}

/// The bytes the disk did not take are not counted. The handle may only read, so its writes fail
/// without a full disk.
#[tokio::test]
async fn a_write_that_failed_is_not_recorded() {
    let fixture = Fixture::start().await;
    let staging = fixture.staging(2000).await;
    tokio::fs::write(&fixture.part_path, [])
        .await
        .expect("part file");
    let mut sink = tokio::fs::File::open(&fixture.part_path)
        .await
        .expect("open for reading");
    let failed = stream(
        &staging,
        &mut sink,
        &payload(1000),
        Then::Breaks,
        Duration::from_secs(60),
    )
    .await;
    assert!(failed.is_err());
    assert_eq!(recorded(&fixture).await, 0);
}

/// Axis A of the recovery matrix for `transfer_file.before_progress_recorded` on the way out of a
/// broken connection: the bytes are synced, the row does not name them, and the next run cuts the
/// part file back to the row and fetches them again.
#[cfg(feature = "failpoints")]
#[tokio::test]
async fn a_crash_while_a_broken_transfer_is_recorded_resumes_at_the_older_checkpoint() {
    let fixture = Fixture::start().await;
    let payload = payload(2 * MIB);
    let size = payload.len() as u64;
    let first = fixture.staging(size).await;
    assert!(matches!(
        first.plan_resume(None).await.expect("plan"),
        Resume::Fresh
    ));
    let mut sink = first.open_part().await.expect("open");
    let guard = rd_core::failpoint::FailpointGuard::once("transfer_file.before_progress_recorded");
    let stopped = stream(
        &first,
        &mut sink,
        &payload[..MIB],
        Then::Breaks,
        Duration::from_secs(60),
    )
    .await;
    assert!(stopped.is_err());
    assert!(guard.fired(), "the crash point was never reached");
    drop(guard);
    drop(sink);
    assert!(rd_files::existing_bytes(&fixture.part_path).await > 0);
    assert_eq!(recorded(&fixture).await, 0);

    let second = fixture.staging(size).await;
    assert_eq!(second.committed(), 0);
    assert_eq!(rd_files::existing_bytes(&fixture.part_path).await, 0);
    let mut sink = second.open_part().await.expect("open");
    let mut whole = payload.as_slice();
    let end = second
        .stream(
            &mut whole,
            &mut sink,
            &rd_limits::ScopedLimiter::unlimited(),
            &tokio_util::sync::CancellationToken::new(),
            Duration::from_secs(60),
        )
        .await
        .expect("stream");
    let outcome = second.finish(sink, end).await.expect("finish");
    assert!(matches!(outcome, RunOutcome::Fetched { .. }), "{outcome:?}");
    let written = tokio::fs::read(&fixture.part_path).await.expect("part");
    assert!(written == payload, "{} bytes arrived", written.len());
}
