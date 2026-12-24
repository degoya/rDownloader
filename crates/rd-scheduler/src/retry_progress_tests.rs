//! RD-1650-18: the retry count starts anew after real progress, and only after it.
//!
//! Against a real database and a scheduler that admits no transfer, so every row is where the
//! test and [`record_error`](crate::failures::record_error) left it. An attempt is played by
//! recording what it confirmed on the disk and then its failure, as every transfer does,
//! whichever protocol it speaks.

use std::path::Path;

use rd_core::{ChunkId, DownloadFile, DownloadId, DownloadState, Failure};
use rd_db::{Database, PersistedChunk};

use crate::common::{ftp_file, row, start, transient};
use crate::{DEFAULT_MAX_RETRIES, PackageSpec, SchedulerHandle};

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;

async fn installation(directory: &Path) -> (SchedulerHandle, Database) {
    let database = open(directory).await;
    (start(directory, &database, 0).await, database)
}

async fn open(directory: &Path) -> Database {
    Database::open(directory.join("retry-progress.sqlite3"))
        .await
        .expect("database")
}

/// One waiting file, by a protocol that has a runner of its own: the count is the queue's.
async fn file(scheduler: &SchedulerHandle, directory: &Path) -> DownloadId {
    let spec = PackageSpec {
        name: "shaky".to_owned(),
        destination: directory.join("storage"),
        category_id: None,
        priority: Some(rd_core::DownloadPriority::default()),
        password: None,
        start_paused: true,
        postprocess_level: None,
        script: None,
        enrichment: Vec::new(),
    };
    let (_, files) = scheduler
        .enqueue_package(spec, vec![ftp_file("file.bin", rd_core::DownloadKind::Ftp)])
        .await
        .expect("enqueue");
    files.first().expect("one file").id
}

/// Plans `total` bytes as one chunk from zero.
async fn plan(database: &Database, id: DownloadId, total: u64) {
    database
        .prepare_transfer(
            id,
            Some(total),
            None,
            None,
            vec![PersistedChunk {
                id: ChunkId::new(),
                start: 0,
                end: Some(total),
                committed: 0,
            }],
        )
        .await
        .expect("plan");
}

/// An attempt that confirmed the file up to `confirmed` before its line broke.
async fn broken_at(
    scheduler: &SchedulerHandle,
    database: &Database,
    id: DownloadId,
    confirmed: u64,
) -> DownloadFile {
    // The attempt's own copy of the row, read before it loaded anything.
    let attempt = row(database, id).await;
    let transfer = database.load_transfer(id).await.expect("transfer");
    let chunk = transfer.chunks.first().expect("the chunk");
    if chunk.committed < confirmed {
        database
            .checkpoint_chunk(chunk.id, confirmed)
            .await
            .expect("checkpoint");
    }
    crate::failures::record_error(scheduler, &attempt, Failure::new(transient(), "line broke"))
        .await
        .expect("record");
    row(database, id).await
}

/// Attempts that each get `step` further than the last, until the file is whole or has failed.
async fn line_that_breaks_every(step: u64, total: u64) -> DownloadFile {
    let directory = tempfile::tempdir().expect("tempdir");
    let (scheduler, database) = installation(directory.path()).await;
    let id = file(&scheduler, directory.path()).await;
    plan(&database, id, total).await;
    let mut current = row(&database, id).await;
    while current.committed_bytes.get() + step < total {
        let confirmed = current.committed_bytes.get() + step;
        current = broken_at(&scheduler, &database, id, confirmed).await;
        if current.state == DownloadState::Failed {
            break;
        }
    }
    scheduler.shutdown().await.expect("shutdown");
    current
}

#[tokio::test]
async fn sixteen_mebibytes_of_a_large_file_start_the_count_anew() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (scheduler, database) = installation(directory.path()).await;
    let id = file(&scheduler, directory.path()).await;
    plan(&database, id, 10 * GIB).await;

    for attempt in 1..=DEFAULT_MAX_RETRIES {
        let waiting = broken_at(&scheduler, &database, id, 16 * MIB - 1).await;
        assert_eq!(waiting.state, DownloadState::RetryWait);
        assert_eq!(waiting.retry_count, attempt, "not enough progress yet");
    }
    let waiting = broken_at(&scheduler, &database, id, 16 * MIB).await;
    assert_eq!(
        waiting.state,
        DownloadState::RetryWait,
        "ended in spite of its progress"
    );
    assert_eq!(waiting.retry_count, 1, "this failure is the first again");

    // The next one is counted from there, not from the start of the file.
    let waiting = broken_at(&scheduler, &database, id, 32 * MIB - 1).await;
    assert_eq!(waiting.retry_count, 2);
    let waiting = broken_at(&scheduler, &database, id, 32 * MIB).await;
    assert_eq!(waiting.retry_count, 1);
    scheduler.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn a_twentieth_of_a_small_file_starts_the_count_anew() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (scheduler, database) = installation(directory.path()).await;
    let id = file(&scheduler, directory.path()).await;
    plan(&database, id, 100 * MIB).await;

    assert_eq!(
        broken_at(&scheduler, &database, id, MIB).await.retry_count,
        1
    );
    let waiting = broken_at(&scheduler, &database, id, 5 * MIB - 1).await;
    assert_eq!(waiting.retry_count, 2);
    let waiting = broken_at(&scheduler, &database, id, 5 * MIB).await;
    assert_eq!(waiting.retry_count, 1);
    scheduler.shutdown().await.expect("shutdown");
}

/// The source ends the file at the same byte every time: one new start of the count at most,
/// then the attempts run out.
#[tokio::test]
async fn a_source_that_always_breaks_at_the_same_place_ends() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (scheduler, database) = installation(directory.path()).await;
    let id = file(&scheduler, directory.path()).await;
    plan(&database, id, GIB).await;

    for attempt in 1..=DEFAULT_MAX_RETRIES {
        let waiting = broken_at(&scheduler, &database, id, 700 * MIB).await;
        assert_eq!(waiting.state, DownloadState::RetryWait);
        assert_eq!(waiting.retry_count, attempt);
    }
    let ended = broken_at(&scheduler, &database, id, 700 * MIB).await;
    assert_eq!(ended.state, DownloadState::Failed);
    scheduler.shutdown().await.expect("shutdown");
}

/// Every attempt loads the same 700 MiB again from zero: none of it is progress.
#[tokio::test]
async fn bytes_loaded_again_after_a_restart_from_zero_are_no_progress() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (scheduler, database) = installation(directory.path()).await;
    let id = file(&scheduler, directory.path()).await;
    plan(&database, id, GIB).await;
    assert_eq!(
        broken_at(&scheduler, &database, id, 700 * MIB)
            .await
            .retry_count,
        1
    );

    for attempt in 2..=DEFAULT_MAX_RETRIES {
        database.reset_transfer(id).await.expect("start over");
        plan(&database, id, GIB).await;
        let waiting = broken_at(&scheduler, &database, id, 700 * MIB).await;
        assert_eq!(waiting.retry_count, attempt, "counted again");
    }
    // Beyond the highest mark it is progress again.
    let waiting = broken_at(&scheduler, &database, id, 716 * MIB).await;
    assert_eq!(waiting.retry_count, 1);
    scheduler.shutdown().await.expect("shutdown");
}

/// The attempt itself gives its bytes up, as after a checksum that failed: loading them once more
/// is no progress either.
#[tokio::test]
async fn bytes_an_attempt_gave_up_are_no_progress_the_second_time() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (scheduler, database) = installation(directory.path()).await;
    let id = file(&scheduler, directory.path()).await;
    plan(&database, id, GIB).await;
    let chunk = database.load_transfer(id).await.expect("transfer").chunks[0].id;
    database
        .checkpoint_chunk(chunk, 700 * MIB)
        .await
        .expect("checkpoint");
    database.reset_transfer(id).await.expect("start over");
    plan(&database, id, GIB).await;

    for attempt in 1..=3 {
        let waiting = broken_at(&scheduler, &database, id, 700 * MIB).await;
        assert_eq!(waiting.retry_count, attempt);
    }
    scheduler.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn the_mark_survives_a_restart_of_the_service() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (scheduler, database) = installation(directory.path()).await;
    let id = file(&scheduler, directory.path()).await;
    plan(&database, id, GIB).await;
    broken_at(&scheduler, &database, id, 100 * MIB).await;
    scheduler.shutdown().await.expect("shutdown");
    drop(scheduler);
    drop(database);

    let (scheduler, database) = installation(directory.path()).await;
    let waiting = broken_at(&scheduler, &database, id, 100 * MIB).await;
    assert_eq!(waiting.retry_count, 2, "old progress counted once more");
    let waiting = broken_at(&scheduler, &database, id, 116 * MIB).await;
    assert_eq!(waiting.retry_count, 1);
    scheduler.shutdown().await.expect("shutdown");
}

/// A round of the automatic retry and a resume by hand give the attempts back, and the
/// progress is measured from there.
#[tokio::test]
async fn a_fresh_budget_measures_progress_from_where_the_file_stands() {
    for by_hand in [false, true] {
        let directory = tempfile::tempdir().expect("tempdir");
        let (scheduler, database) = installation(directory.path()).await;
        let id = file(&scheduler, directory.path()).await;
        plan(&database, id, GIB).await;
        broken_at(&scheduler, &database, id, 10 * MIB).await;
        database
            .record_failure(id, Failure::new(transient(), "given up"), None)
            .await
            .expect("give up");
        if by_hand {
            database.resume_downloads(vec![id]).await.expect("resume");
        } else {
            database.auto_retry_download(id).await.expect("round");
        }
        assert_eq!(row(&database, id).await.retry_count, 0);

        let waiting = broken_at(&scheduler, &database, id, 25 * MIB).await;
        assert_eq!(waiting.retry_count, 1);
        let waiting = broken_at(&scheduler, &database, id, 26 * MIB - 1).await;
        assert_eq!(waiting.retry_count, 2, "by hand: {by_hand}");
        let waiting = broken_at(&scheduler, &database, id, 26 * MIB).await;
        assert_eq!(waiting.retry_count, 1);
        scheduler.shutdown().await.expect("shutdown");
    }
}

/// What a line that breaks after every mebibyte gets to: with the eleven retries of the
/// default, up to 220 MiB (a twentieth is 11 MiB) it arrives, beyond it does not.
#[tokio::test]
async fn a_line_that_breaks_after_every_mebibyte_finishes_a_file_of_220_mebibytes() {
    let whole = line_that_breaks_every(MIB, 220 * MIB).await;
    assert_eq!(whole.state, DownloadState::RetryWait);
    assert_eq!(whole.committed_bytes.get(), 219 * MIB);

    let ended = line_that_breaks_every(MIB, 400 * MIB).await;
    assert_eq!(ended.state, DownloadState::Failed);
    assert_eq!(ended.committed_bytes.get(), 12 * MIB);

    let whole = line_that_breaks_every(2 * MIB, GIB / 2).await;
    assert_eq!(whole.state, DownloadState::RetryWait);
    assert_eq!(whole.committed_bytes.get(), GIB / 2 - 2 * MIB);
}

/// A mirror that gets on keeps the group's turn; one that does not hands it over once its
/// attempts are spent, as before.
#[tokio::test]
async fn a_mirror_that_gets_on_keeps_the_turn() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (scheduler, database) = installation(directory.path()).await;
    let members =
        crate::mirror_fallback_tests::enqueue_mirrors(&scheduler, directory.path(), 2).await;
    let (first, second) = (members[0].id, members[1].id);
    plan(&database, first, GIB).await;

    for _ in 0..DEFAULT_MAX_RETRIES {
        broken_at(&scheduler, &database, first, MIB).await;
    }
    let waiting = broken_at(&scheduler, &database, first, 16 * MIB).await;
    assert_eq!(waiting.state, DownloadState::RetryWait);
    assert_eq!(row(&database, second).await.state, DownloadState::Skipped);

    for _ in 0..DEFAULT_MAX_RETRIES {
        broken_at(&scheduler, &database, first, 16 * MIB).await;
    }
    assert_eq!(row(&database, first).await.state, DownloadState::Failed);
    assert_eq!(row(&database, second).await.state, DownloadState::Queued);
    scheduler.shutdown().await.expect("shutdown");
}
