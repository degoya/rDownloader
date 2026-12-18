//! RD-1560-06: the capacity supervision neither holds the queue on a probe that never answers
//! nor lifts a block whose rows it could not read.

use std::{
    path::Path,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use rd_core::{DownloadFile, DownloadKind, DownloadPackage, DownloadState};
use rd_files::StorageTarget;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::common::{fallback, state as state_of};
use crate::{
    BlockReason, ExternalRunner, FileSpec, PackageSpec, RunLimits, RunOutcome, SchedulerConfig,
    SchedulerHandle,
};

/// What the waiting download still has to write.
const SIZE: u64 = 1024 * 1024;

/// Says when it is handed a file and holds it until it is cancelled.
struct Starts(Arc<Notify>);

#[async_trait::async_trait]
impl ExternalRunner for Starts {
    fn kind(&self) -> DownloadKind {
        DownloadKind::Ftp
    }

    fn slot_capacity(&self) -> usize {
        1
    }

    fn reuse(&self) -> rd_core::ReuseCapability {
        rd_core::ReuseCapability::default()
    }

    async fn run(
        &self,
        _file: &DownloadFile,
        _package: &DownloadPackage,
        cancellation: CancellationToken,
        _limits: RunLimits,
    ) -> anyhow::Result<RunOutcome> {
        self.0.notify_one();
        cancellation.cancelled().await;
        Ok(RunOutcome::Stopped)
    }
}

async fn scheduler_over(
    directory: &Path,
    runners: Vec<Arc<dyn ExternalRunner>>,
) -> (SchedulerHandle, rd_db::Database) {
    let database = rd_db::Database::open(directory.join("probe.sqlite3"))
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
    (scheduler, database)
}

fn spec(directory: &Path) -> PackageSpec {
    PackageSpec {
        name: "waiting".to_owned(),
        destination: directory.join("storage"),
        category_id: None,
        priority: Some(rd_core::DownloadPriority::default()),
        password: None,
        start_paused: false,
        postprocess_level: None,
        script: None,
        enrichment: Vec::new(),
    }
}

fn file(name: &str) -> FileSpec {
    FileSpec {
        source: format!("ftp://files.example/{name}").parse().expect("url"),
        file_name: name.to_owned(),
        size: Some(rd_core::ByteCount::new(SIZE).expect("size")),
        account_id: None,
        proxy_profile_id: None,
        auth_profile: rd_core::AuthProfileSelection::default(),
        kind: DownloadKind::Ftp,
        media: None,
        remote_credential_id: None,
        replay: None,
        mirror_group: None,
        skipped: false,
        enrichment: Vec::new(),
        secret_fragment: None,
        source_set: None,
    }
}

async fn fallback_blocked(scheduler: &SchedulerHandle) -> bool {
    scheduler
        .capacity()
        .is_blocked(StorageTarget::Fallback)
        .await
}

/// How many blocks are written down for the next start.
async fn persisted_blocks(database: &rd_db::Database) -> usize {
    database
        .get_setting("storage.capacity_blocks")
        .await
        .expect("read")
        .and_then(|blocks| blocks.as_array().map(Vec::len))
        .unwrap_or(0)
}

/// A share that stopped answering: the supervisor's probe hangs for good, and a download that
/// starts to wait while it does still starts within two seconds.
#[tokio::test]
async fn a_probe_that_never_answers_does_not_hold_the_queue() {
    let directory = tempfile::tempdir().expect("temp");
    let started = Arc::new(Notify::new());
    let (scheduler, _database) = scheduler_over(
        directory.path(),
        vec![Arc::new(Starts(Arc::clone(&started)))],
    )
    .await;
    let seam = &scheduler.capacity_probes.seam;
    seam.hang.store(true, Ordering::Release);
    // The supervisor probes on its fourth tick; from then on the probe never returns.
    tokio::time::timeout(Duration::from_secs(10), seam.hanging.notified())
        .await
        .expect("the supervisor began its probe");

    std::fs::create_dir_all(directory.path().join("storage")).expect("destination");
    scheduler
        .enqueue_package(spec(directory.path()), vec![file("waiting.bin")])
        .await
        .expect("enqueue");
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .expect("the waiting download started while the probe hangs");
    scheduler.shutdown().await.expect("shutdown");
}

/// A read that fails on the release leaves the target blocked, on disk as in memory; the next
/// round releases it and requeues the rows its block held back.
#[tokio::test]
async fn a_failed_read_on_the_release_keeps_the_target_blocked_for_the_next_round() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler_over(directory.path(), Vec::new()).await;
    // Every round below is the test's own.
    scheduler.shutdown().await.expect("shutdown");
    let path = fallback(&scheduler).await;
    let minimum = scheduler.capacity().minimum_free_bytes(&path).await;
    let (_, files) = scheduler
        .enqueue_package(spec(directory.path()), vec![file("held.bin")])
        .await
        .expect("enqueue");
    let id = files[0].id;
    database
        .transition_download(id, DownloadState::Resolving)
        .await
        .expect("resolving");
    database
        .block_download(id, BlockReason::Capacity.as_str())
        .await
        .expect("blocked");
    scheduler
        .supervise_target(StorageTarget::Fallback, &path, minimum - 1)
        .await
        .expect("below the threshold");
    assert!(fallback_blocked(&scheduler).await);

    // The automatic release and the manual one: each read fails, neither lifts the block.
    let seam = &scheduler.capacity_probes.seam;
    seam.failing_release_reads.store(1, Ordering::Release);
    scheduler
        .supervise_target(StorageTarget::Fallback, &path, minimum + SIZE)
        .await
        .expect_err("the release read failed");
    seam.failing_release_reads.store(1, Ordering::Release);
    scheduler
        .resume_storage(StorageTarget::Fallback)
        .await
        .expect_err("the manual release read failed");
    assert!(
        fallback_blocked(&scheduler).await,
        "still blocked in memory"
    );
    assert_eq!(
        persisted_blocks(&database).await,
        1,
        "still blocked on disk"
    );
    assert_eq!(state_of(&database, id).await, DownloadState::Blocked);

    scheduler
        .supervise_target(StorageTarget::Fallback, &path, minimum + SIZE)
        .await
        .expect("the next round");
    assert!(!fallback_blocked(&scheduler).await, "released");
    assert_eq!(persisted_blocks(&database).await, 0);
    assert_eq!(state_of(&database, id).await, DownloadState::Queued);
}
