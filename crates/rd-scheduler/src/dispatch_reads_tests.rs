//! RD-1560-20 -- what the dispatch pass and the supervision steps read, counted by the read log.
//!
//! A pass with every counted place taken reads at most one narrow query, however long the queue
//! is, and none at all while no kind runs beside the limit; a supervision step reads as often
//! with many packages and files as with one.

use std::{path::Path, sync::Arc, time::Duration};

use rd_core::{DownloadFile, DownloadId, DownloadKind, DownloadPackage, Timestamp};
use tokio_util::sync::CancellationToken;

use crate::{
    ExternalRunner, FileSpec, HoldSource, PackageSpec, RunLimits, RunOutcome, SchedulerConfig,
    SchedulerHandle, queue_reads::QueueRead,
};

/// A live recording: it runs beside `max_active_files` and holds its file until cancelled.
struct Live;

#[async_trait::async_trait]
impl ExternalRunner for Live {
    fn kind(&self) -> DownloadKind {
        DownloadKind::Record
    }

    fn slot_capacity(&self) -> usize {
        4
    }

    fn counts_against_global_limit(&self) -> bool {
        false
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
        cancellation.cancelled().await;
        Ok(RunOutcome::Stopped)
    }
}

/// A scheduler of `parallel` places whose supervisor starts nothing: held like the selection
/// tests' queue, so a pass driven here still starts what it may.
async fn queue(
    directory: &Path,
    parallel: usize,
    runners: Vec<Arc<dyn ExternalRunner>>,
) -> SchedulerHandle {
    let database = rd_db::Database::open(directory.join("reads.sqlite3"))
        .await
        .expect("database");
    let secrets = rd_secrets::SecretStore::open(directory.join("secrets"))
        .await
        .expect("secrets");
    let scheduler = SchedulerHandle::start(
        database,
        SchedulerConfig {
            max_active_files: parallel,
            ..SchedulerConfig::for_directory(directory.join("downloads"))
        },
        secrets,
        None,
        runners,
    )
    .await
    .expect("scheduler");
    scheduler
        .set_network_hold(HoldSource::Power, Some("test.fixed_clock"))
        .await;
    scheduler
}

fn file(name: &str, kind: DownloadKind) -> FileSpec {
    FileSpec {
        source: format!("https://files.example/{name}")
            .parse()
            .expect("url"),
        file_name: name.to_owned(),
        size: None,
        account_id: None,
        proxy_profile_id: None,
        auth_profile: rd_core::AuthProfileSelection::default(),
        kind,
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

/// One package of `files`, queued.
async fn package(
    scheduler: &SchedulerHandle,
    directory: &Path,
    name: &str,
    files: Vec<FileSpec>,
) -> Vec<DownloadFile> {
    let spec = PackageSpec {
        name: name.to_owned(),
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

/// Takes `count` counted places with stand-ins that hold no row; answers their ids.
async fn take_places(scheduler: &SchedulerHandle, count: usize) -> Vec<DownloadId> {
    let mut active = scheduler.active.lock().await;
    let mut ids = Vec::with_capacity(count);
    for _ in 0..count {
        let id = DownloadId::new();
        active.tokens.insert(id, CancellationToken::new());
        ids.push(id);
    }
    ids
}

/// Stops the supervisor and lets an iteration it was in finish, so the log holds the reads of
/// the test's own calls only.
async fn stop_supervisor(scheduler: &SchedulerHandle) {
    scheduler.shutdown().await.expect("shutdown");
    tokio::time::sleep(Duration::from_millis(200)).await;
    scheduler.reads.take();
}

async fn pass(scheduler: &SchedulerHandle) {
    scheduler
        .dispatch_pass(Timestamp::now(), &mut std::collections::HashMap::new())
        .await
        .expect("pass");
}

/// The finding: 5 000 waiting rows and every place taken, and the pass read them all, JSON and
/// all, and then every package. Now it reads the startable rows of the kinds that run beside
/// the limit, an index probe that finds none here, and stops.
#[tokio::test]
async fn a_full_queue_of_five_thousand_rows_costs_one_narrow_read() {
    let directory = tempfile::tempdir().expect("temp");
    let scheduler = queue(directory.path(), 2, vec![Arc::new(Live)]).await;
    let files = (0..5_000)
        .map(|index| file(&format!("{index}.bin"), DownloadKind::Http))
        .collect();
    package(&scheduler, directory.path(), "long", files).await;
    // Nothing is claimed below, so the supervisor can go and its reads stay out of the count.
    stop_supervisor(&scheduler).await;
    take_places(&scheduler, 2).await;

    pass(&scheduler).await;
    assert_eq!(
        scheduler.reads.take(),
        [QueueRead::StartableBeside],
        "one narrow read and nothing else of the queue"
    );
}

/// Without a kind that runs beside the limit, a full queue is not read at all; with a place
/// free, the pass reads the startable rows and their packages' gates, one query each.
#[tokio::test]
async fn a_full_queue_without_a_kind_beside_the_limit_is_not_read() {
    let directory = tempfile::tempdir().expect("temp");
    let scheduler = queue(directory.path(), 1, Vec::new()).await;
    let files = (0..20)
        .map(|index| file(&format!("{index}.bin"), DownloadKind::Http))
        .collect();
    package(&scheduler, directory.path(), "first", files).await;
    let files = (0..20)
        .map(|index| file(&format!("{index}.bin"), DownloadKind::Http))
        .collect();
    package(&scheduler, directory.path(), "second", files).await;
    stop_supervisor(&scheduler).await;
    take_places(&scheduler, 1).await;

    pass(&scheduler).await;
    let reads = scheduler.reads.take();
    assert!(reads.is_empty(), "nothing could start: {reads:?}");

    // A place free: the shut-down scheduler refuses the start itself, after the reads.
    scheduler.active.lock().await.tokens.clear();
    pass(&scheduler).await;
    assert_eq!(
        scheduler.reads.take(),
        [QueueRead::Startable, QueueRead::PackageGates],
        "the packages of the startable rows in one read, not every package"
    );
}

/// A recording still starts while every counted place is taken, and the files that need a place
/// are not even read.
#[tokio::test]
async fn a_recording_starts_beside_a_full_limit() {
    let directory = tempfile::tempdir().expect("temp");
    let scheduler = queue(directory.path(), 1, vec![Arc::new(Live)]).await;
    let files = package(
        &scheduler,
        directory.path(),
        "mixed",
        vec![
            file("a.bin", DownloadKind::Http),
            file("live", DownloadKind::Record),
        ],
    )
    .await;
    let stand_ins = take_places(&scheduler, 1).await;

    // The supervisor runs beside this pass (a start needs a scheduler that is not shut
    // down), and its other steps read too: only the dispatch's own reads are counted.
    scheduler.reads.take();
    pass(&scheduler).await;
    assert_eq!(scheduler.reads.count(QueueRead::StartableBeside), 1);
    assert_eq!(
        scheduler.reads.count(QueueRead::Startable),
        0,
        "the files that need a place are not read"
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let active = scheduler.active.lock().await;
        if active.exempt.contains(&files[1].id) {
            assert!(
                !active.tokens.contains_key(&files[0].id),
                "the HTTP file has no place"
            );
            break;
        }
        drop(active);
        assert!(
            tokio::time::Instant::now() < deadline,
            "the recording did not start"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The stand-ins have no attempt to end; the shutdown would wait for them.
    let mut active = scheduler.active.lock().await;
    for id in &stand_ins {
        active.tokens.remove(id);
    }
    drop(active);
    scheduler.shutdown().await.expect("shutdown");
}

/// The reads of the rate sampling, the download window and the storage release check, each with
/// `packages` packages of `files` running files.
async fn reads_per_step(packages: usize, files: usize) -> Vec<Vec<QueueRead>> {
    let directory = tempfile::tempdir().expect("temp");
    let scheduler = queue(directory.path(), 0, Vec::new()).await;
    stop_supervisor(&scheduler).await;
    let mut destination = None;
    for index in 0..packages {
        let specs = (0..files)
            .map(|file_index| file(&format!("{file_index}.bin"), DownloadKind::Http))
            .collect();
        let created = package(&scheduler, directory.path(), &format!("p{index}"), specs).await;
        // As if they ran: the steps look at the files that hold a slot.
        let mut active = scheduler.active.lock().await;
        for file in &created {
            active.tokens.insert(file.id, CancellationToken::new());
        }
        drop(active);
        if destination.is_none() {
            let package = scheduler
                .database
                .get_package(created[0].package_id)
                .await
                .expect("read")
                .expect("there");
            destination = Some(std::path::PathBuf::from(package.destination));
        }
    }
    let destination = destination.expect("a package");
    let target = scheduler.capacity().target_for(&destination).await;

    scheduler.reads.take();
    scheduler.supervise_rates().await.expect("rates");
    let rates = scheduler.reads.take();
    scheduler
        .supervise_download_windows()
        .await
        .expect("window");
    let window = scheduler.reads.take();
    scheduler
        .something_could_start(target, &destination, u64::MAX)
        .await
        .expect("release check");
    let release = scheduler.reads.take();
    scheduler.active.lock().await.tokens.clear();
    vec![rates, window, release]
}

/// The N+1 reads: a row per running file for the rates, every package and a row per file for
/// the window, every package and then each package's files for the storage release. Each step
/// now reads as often with sixty files in six packages as with one.
#[tokio::test]
async fn a_supervision_step_reads_as_often_with_many_files_as_with_one() {
    let one = reads_per_step(1, 1).await;
    assert_eq!(
        one,
        [
            vec![QueueRead::RunningFigures],
            vec![
                QueueRead::WindowRecord,
                QueueRead::WindowFiles,
                QueueRead::PackageGates
            ],
            vec![
                QueueRead::BlockedBy,
                QueueRead::Destinations,
                QueueRead::FilesAt
            ],
        ]
    );
    assert_eq!(reads_per_step(6, 10).await, one);
}
