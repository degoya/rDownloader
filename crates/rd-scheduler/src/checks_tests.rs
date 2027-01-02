//! RD-1790-02 -- the download place is free while a fetched file is checked.
//!
//! Against the real queue: a real database, the running supervise loop, files fetched from a
//! local server. A check stands still in its middle for as long as the case wants it to.

use std::{path::Path, sync::Arc, time::Duration};

use rd_core::{
    ChecksumAlgorithm, DownloadFile, DownloadId, DownloadKind, DownloadPackage, DownloadState,
    ExpectedChecksum,
};
use rd_db::StopMarkTarget;
use tokio_util::sync::CancellationToken;

use crate::{
    ExternalRunner, FileSpec, PackageSpec, RunLimits, RunOutcome, RuntimeSettings, SchedulerConfig,
    SchedulerHandle,
    checks::CHECK_PLACES,
    common::{ftp_file, row, state},
    pattern_server::{PatternServer, assert_intact, file_spec, until},
};

/// A queue of `limit` download places over `database`.
async fn queue(
    directory: &Path,
    limit: usize,
    runners: Vec<Arc<dyn ExternalRunner>>,
) -> (SchedulerHandle, rd_db::Database) {
    let database = rd_db::Database::open(directory.join("checks.sqlite3"))
        .await
        .expect("database");
    let secrets = rd_secrets::SecretStore::open(directory.join("secrets"))
        .await
        .expect("secrets");
    let scheduler = SchedulerHandle::start(
        database.clone(),
        SchedulerConfig::for_directory(directory.join("downloads")),
        secrets,
        None,
        runners,
    )
    .await
    .expect("scheduler");
    scheduler.storage_recovery_finished().await;
    scheduler
        .update_runtime_settings(RuntimeSettings {
            max_active_files: limit,
            max_retries: 0,
            ..RuntimeSettings::default()
        })
        .await
        .expect("settings");
    (scheduler, database)
}

/// One package of queued `files`.
async fn enqueue(
    scheduler: &SchedulerHandle,
    directory: &Path,
    files: Vec<FileSpec>,
) -> Vec<DownloadFile> {
    let spec = PackageSpec {
        name: "release".to_owned(),
        destination: directory.join("storage"),
        category_id: None,
        priority: Some(rd_core::DownloadPriority::default()),
        password: None,
        start_paused: false,
        postprocess_level: None,
        script: None,
        enrichment: Vec::new(),
    };
    scheduler
        .enqueue_package(spec, files)
        .await
        .expect("enqueue")
        .1
}

/// `count` files of the server, `0.bin` first.
fn served(server: &PatternServer, count: usize) -> Vec<FileSpec> {
    (0..count)
        .map(|index| {
            let name = format!("{index}.bin");
            file_spec(&name, &server.link(&name))
        })
        .collect()
}

/// Waits until `wanted` files are being checked without a download place.
async fn until_checked(scheduler: &SchedulerHandle, wanted: usize) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let active = scheduler.active.lock().await;
        let (free, checked) = (active.checks.without_a_place(), active.checks.ids().len());
        drop(active);
        if free == wanted {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{free} files gave their place back, {checked} are being checked"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Waits until nothing runs and no place of any kind is taken.
async fn until_idle(scheduler: &SchedulerHandle) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let active = scheduler.active.lock().await;
        let idle = active.tokens.is_empty()
            && active.counted() == 0
            && active.checks.ids().is_empty()
            && active.pooled.is_empty();
        drop(active);
        if idle && scheduler.checks.free_places() == CHECK_PLACES {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "a place was kept");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A few ticks of the supervise loop, for "nothing happened".
async fn ticks() {
    tokio::time::sleep(Duration::from_millis(1_500)).await;
}

async fn states(database: &rd_db::Database, files: &[DownloadFile]) -> Vec<DownloadState> {
    let mut states = Vec::new();
    for file in files {
        states.push(state(database, file.id).await);
    }
    states
}

#[tokio::test]
async fn the_next_file_loads_while_the_one_before_is_checked() {
    let directory = tempfile::tempdir().expect("tempdir");
    let server = PatternServer::start().await;
    let (scheduler, database) = queue(directory.path(), 1, Vec::new()).await;
    scheduler.checks.hold_all();
    let files = enqueue(&scheduler, directory.path(), served(&server, 2)).await;

    // One download place, and both files were fetched: the second one while the first is checked.
    until_checked(&scheduler, 2).await;
    assert_eq!(server.starts().len(), 2);
    assert_eq!(
        states(&database, &files).await,
        [DownloadState::Verifying; 2]
    );

    scheduler.checks.let_go(2);
    for file in &files {
        until(&database, file.id, DownloadState::Completed).await;
        let finished = row(&database, file.id).await;
        assert_intact(
            &server,
            &directory
                .path()
                .join("storage/release")
                .join(&finished.file_name),
        )
        .await;
    }
    until_idle(&scheduler).await;
    scheduler.shutdown().await.expect("shutdown");
}

/// A disk that checks more slowly than the line delivers slows the queue down.
#[tokio::test]
async fn a_file_without_a_check_place_keeps_its_download_place() {
    let directory = tempfile::tempdir().expect("tempdir");
    let server = PatternServer::start().await;
    let (scheduler, database) = queue(directory.path(), 1, Vec::new()).await;
    scheduler.checks.hold_all();
    let files = enqueue(&scheduler, directory.path(), served(&server, 4)).await;

    until_checked(&scheduler, CHECK_PLACES).await;
    until(&database, files[2].id, DownloadState::Verifying).await;
    ticks().await;
    assert_eq!(scheduler.active.lock().await.counted(), 1);
    assert_eq!(
        states(&database, &files).await,
        [
            DownloadState::Verifying,
            DownloadState::Verifying,
            DownloadState::Verifying,
            DownloadState::Queued,
        ],
        "the third file has no check place, so the fourth has no download place"
    );

    scheduler.checks.let_go(1);
    until(&database, files[3].id, DownloadState::Verifying).await;
    scheduler.checks.let_go(3);
    for file in &files {
        until(&database, file.id, DownloadState::Completed).await;
    }
    until_idle(&scheduler).await;
    scheduler.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn nothing_starts_behind_the_stop_mark_while_its_file_is_checked() {
    let directory = tempfile::tempdir().expect("tempdir");
    let server = PatternServer::start().await;
    let (scheduler, database) = queue(directory.path(), 1, Vec::new()).await;
    scheduler.checks.hold_all();
    let files = enqueue(&scheduler, directory.path(), served(&server, 1)).await;
    scheduler
        .set_stop_mark(StopMarkTarget::Download(files[0].id))
        .await
        .expect("mark");
    let behind = enqueue(&scheduler, directory.path(), served(&server, 1)).await;

    until(&database, files[0].id, DownloadState::Verifying).await;
    ticks().await;
    assert_eq!(state(&database, behind[0].id).await, DownloadState::Queued);

    scheduler.checks.let_go(1);
    until(&database, behind[0].id, DownloadState::Paused).await;
    assert_eq!(
        state(&database, files[0].id).await,
        DownloadState::Completed
    );
    assert!(scheduler.queue_pause().await.is_some());
    assert_eq!(server.starts().len(), 1);
    scheduler.shutdown().await.expect("shutdown");
}

/// The mark comes when the file gave its place back long ago; taking it away lets the queue go.
#[tokio::test]
async fn a_stop_mark_set_during_the_check_holds_the_queue_until_it_is_cleared() {
    let directory = tempfile::tempdir().expect("tempdir");
    let server = PatternServer::start().await;
    let (scheduler, database) = queue(directory.path(), 1, Vec::new()).await;
    scheduler.checks.hold_all();
    let files = enqueue(&scheduler, directory.path(), served(&server, 1)).await;
    until_checked(&scheduler, 1).await;
    scheduler
        .set_stop_mark(StopMarkTarget::Package(files[0].package_id))
        .await
        .expect("mark");
    ticks().await;
    let behind = enqueue(&scheduler, directory.path(), served(&server, 1)).await;
    ticks().await;
    assert_eq!(state(&database, behind[0].id).await, DownloadState::Queued);

    scheduler.clear_stop_mark().await.expect("clear");
    until(&database, behind[0].id, DownloadState::Verifying).await;
    scheduler.checks.let_go(2);
    until_idle(&scheduler).await;
    scheduler.shutdown().await.expect("shutdown");
}

/// One file is cancelled in its check and one while it waits for a check place; a pause ends
/// neither, for the file is complete.
#[tokio::test]
async fn a_cancelled_check_gives_every_place_back() {
    let directory = tempfile::tempdir().expect("tempdir");
    let server = PatternServer::start().await;
    let (scheduler, database) = queue(directory.path(), 1, Vec::new()).await;
    scheduler.checks.hold_all();
    let files = enqueue(&scheduler, directory.path(), served(&server, 4)).await;
    until_checked(&scheduler, CHECK_PLACES).await;
    until(&database, files[2].id, DownloadState::Verifying).await;

    scheduler.pause(files[0].id).await.expect("pause");
    scheduler.cancel(files[2].id).await.expect("cancel waiting");
    until(&database, files[2].id, DownloadState::Cancelled).await;
    // Its download place went to the last file, which now waits for a check place itself.
    until(&database, files[3].id, DownloadState::Verifying).await;
    scheduler.cancel(files[1].id).await.expect("cancel checked");
    until(&database, files[1].id, DownloadState::Cancelled).await;
    assert_eq!(
        state(&database, files[0].id).await,
        DownloadState::Verifying
    );

    scheduler.checks.let_go(2);
    for file in [&files[0], &files[3]] {
        until(&database, file.id, DownloadState::Completed).await;
    }
    until_idle(&scheduler).await;
    scheduler.shutdown().await.expect("shutdown");
}

/// A check that cannot read its file ends like any failure: the row says so, the places are free.
#[tokio::test]
async fn a_failed_check_gives_every_place_back() {
    let directory = tempfile::tempdir().expect("tempdir");
    let server = PatternServer::start().await;
    let (scheduler, database) = queue(directory.path(), 1, Vec::new()).await;
    scheduler.checks.hold_all();
    let files = enqueue(&scheduler, directory.path(), served(&server, 1)).await;
    until_checked(&scheduler, 1).await;
    let part = directory
        .path()
        .join("storage/release/.rdownloader")
        .join(format!("{}.part", files[0].id));
    tokio::fs::remove_file(&part).await.expect("the part file");
    scheduler.checks.let_go(1);
    until_failed(&database, files[0].id).await;
    until_idle(&scheduler).await;
    scheduler.shutdown().await.expect("shutdown");
}

/// The service stops in the middle of a check: it does not wait for its end, and the next start
/// checks the file again.
#[tokio::test]
async fn a_stop_of_the_service_ends_the_check() {
    let directory = tempfile::tempdir().expect("tempdir");
    let server = PatternServer::start().await;
    let (scheduler, database) = queue(directory.path(), 1, Vec::new()).await;
    scheduler.checks.hold_all();
    let files = enqueue(&scheduler, directory.path(), served(&server, 1)).await;
    until_checked(&scheduler, 1).await;
    scheduler.shutdown().await.expect("shutdown");
    assert!(scheduler.active.lock().await.tokens.is_empty(), "it waited");
    assert_eq!(
        state(&database, files[0].id).await,
        DownloadState::Verifying
    );

    let restarted = crate::common::start(directory.path(), &database, 1).await;
    until(&database, files[0].id, DownloadState::Completed).await;
    restarted.shutdown().await.expect("shutdown");
}

async fn until_failed(database: &rd_db::Database, id: DownloadId) -> DownloadFile {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let row = row(database, id).await;
        if row.state == DownloadState::Failed {
            return row;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "it is {:?}",
            row.state
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Leaves each file in staging, whole, one at a time.
struct Fetches;

#[async_trait::async_trait]
impl ExternalRunner for Fetches {
    fn kind(&self) -> DownloadKind {
        DownloadKind::Ftp
    }

    fn slot_capacity(&self) -> usize {
        1
    }

    fn reuse(&self) -> rd_core::ReuseCapability {
        rd_core::ReuseCapability::default()
    }

    fn leaves_in_staging(&self) -> bool {
        true
    }

    async fn run(
        &self,
        file: &DownloadFile,
        package: &DownloadPackage,
        _cancellation: CancellationToken,
        _limits: RunLimits,
    ) -> anyhow::Result<RunOutcome> {
        let staging = Path::new(&package.destination).join(".rdownloader");
        tokio::fs::create_dir_all(&staging).await?;
        let part_path = staging.join(format!("{}.part", file.id));
        tokio::fs::write(&part_path, b"not what was announced").await?;
        Ok(RunOutcome::Fetched { part_path })
    }
}

/// The slot of a kind is free during the check as well, and a wrong checksum still fails.
#[tokio::test]
async fn a_wrong_checksum_fails_while_the_next_file_of_its_kind_runs() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (scheduler, database) = queue(directory.path(), 1, vec![Arc::new(Fetches)]).await;
    scheduler.checks.hold_all();
    let set = rd_core::SourceSet {
        sources: Vec::new(),
        size: None,
        checksum: Some(ExpectedChecksum {
            algorithm: ChecksumAlgorithm::Sha256,
            value: "00".repeat(32),
        }),
        pieces: None,
        local_network: false,
    };
    let wrong = FileSpec {
        source_set: Some(Box::new(set)),
        ..ftp_file("wrong.bin", DownloadKind::Ftp)
    };
    let files = enqueue(
        &scheduler,
        directory.path(),
        vec![wrong, ftp_file("right.bin", DownloadKind::Ftp)],
    )
    .await;
    until_checked(&scheduler, 2).await;

    scheduler.checks.let_go(2);
    let failed = until_failed(&database, files[0].id).await;
    assert_eq!(
        failed
            .last_error
            .and_then(|failure| failure.code)
            .as_deref(),
        Some(crate::finish::CHECKSUM_MISMATCH_CODE)
    );
    until(&database, files[1].id, DownloadState::Completed).await;
    until_idle(&scheduler).await;
    scheduler.shutdown().await.expect("shutdown");
}
