//! RD-1620-11: a package that settled without a file finishing — before a restart, or because
//! its last unfinished file was removed — gets its post-processing, and one that already had it
//! is left alone.

use std::{path::PathBuf, time::Duration};

use rd_core::{DownloadId, DownloadState, PackageId, PackageState, Timestamp};
use rd_db::{Database, NewDownload};

use crate::{
    ExtractionConfig, ExtractionService, ExtractionTrigger,
    tests::{run_extraction, seed_nested_package, wait_until_finished, zip_bytes},
};

/// A running service whose listener hears what happens from here on.
async fn start(database: &Database, temp: &std::path::Path) -> ExtractionService {
    let service = ExtractionService::start(
        database.clone(),
        ExtractionConfig {
            default_passwords_file: temp.join("passwords.txt"),
            rar_timeout: Duration::from_secs(5),
            default_scripts_directory: temp.join("scripts"),
            hold: rd_core::PostprocessHold::new(),
            quiet_hold: rd_core::PostprocessHold::new(),
            upload_limit: None,
        },
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    service
}

async fn open(temp: &std::path::Path) -> Database {
    Database::open(temp.join("extract.sqlite"))
        .await
        .expect("database")
}

/// A package whose only file, an archive, is there. Seeded before the service starts, which
/// would take it for settled the moment that file completes.
struct Package {
    id: PackageId,
    folder: PathBuf,
}

impl Package {
    async fn new(database: &Database, temp: &std::path::Path, name: &str) -> Self {
        let folder = temp.join(name);
        let id = seed_nested_package(database, &folder, 1).await;
        Self { id, folder }
    }

    /// Adds a row that never downloads anything.
    async fn add(
        &self,
        database: &Database,
        name: &str,
        state: DownloadState,
        mirror_group: Option<&str>,
    ) -> DownloadId {
        database
            .create_download(NewDownload {
                id: DownloadId::new(),
                package_id: self.id,
                source: format!("https://example.test/{name}").parse().expect("URL"),
                file_name: name.to_owned(),
                total_bytes: None,
                expected_checksum: None,
                account_id: None,
                proxy_profile_id: None,
                auth_profile: rd_core::AuthProfileSelection::Auto,
                initial_state: state,
                kind: rd_core::DownloadKind::Http,
                media: None,
                remote_credential_id: None,
                replay: None,
                mirror_group: mirror_group.map(str::to_owned),
                enrichment: Vec::new(),
                secret_fragment: None,
            })
            .await
            .expect("download")
            .id
    }

    async fn state(&self, database: &Database) -> PackageState {
        database
            .get_package(self.id)
            .await
            .expect("package")
            .expect("package row")
            .state
    }

    /// The steps and when each last changed.
    async fn steps(&self, database: &Database) -> Vec<(String, Timestamp)> {
        database
            .list_postprocess_steps(&self.id.to_string())
            .await
            .expect("steps")
            .into_iter()
            .map(|step| (step.source_path, step.updated_at))
            .collect()
    }

    fn unpacked(&self) -> bool {
        self.folder.join("payload.txt").exists()
    }

    /// Waits until the pipeline completed the package, which nobody but the service asked for.
    async fn wait_until_completed(&self, database: &Database) {
        let completed = tokio::time::timeout(Duration::from_secs(10), async {
            while self.state(database).await != PackageState::Completed {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await;
        assert!(completed.is_ok(), "nobody asked for the post-processing");
        assert!(self.unpacked());
    }
}

/// A second package with one unfinished file, removed after the one a test is about. Events and
/// jobs are taken in order, so once this one completed the other has been decided.
struct Last {
    package: Package,
    row: DownloadId,
}

impl Last {
    async fn new(database: &Database, temp: &std::path::Path) -> Self {
        let package = Package::new(database, temp, "last").await;
        let row = package
            .add(database, "rest.bin", DownloadState::Queued, None)
            .await;
        Self { package, row }
    }

    async fn remove_and_wait(&self, database: &Database, service: &ExtractionService) {
        database.delete_download(self.row).await.expect("remove");
        self.package.wait_until_completed(database).await;
        wait_until_finished(service, self.package.id).await;
    }
}

#[tokio::test]
async fn a_package_waiting_for_its_turn_at_a_restart_is_found_by_the_start() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = open(temp.path()).await;
    let first = Package::new(&database, temp.path(), "first").await;
    let second = Package::new(&database, temp.path(), "second").await;
    let unfinished = Package::new(&database, temp.path(), "unfinished").await;
    unfinished
        .add(&database, "rest.bin", DownloadState::Queued, None)
        .await;

    let service = start(&database, temp.path()).await;
    service.recover().await.expect("recover");
    first.wait_until_completed(&database).await;
    second.wait_until_completed(&database).await;
    service.shutdown().await;

    assert!(!unfinished.unpacked(), "a file of it is still to come");
}

#[tokio::test]
async fn removing_the_last_unfinished_file_starts_the_post_processing() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = open(temp.path()).await;
    let package = Package::new(&database, temp.path(), "single").await;
    let row = package
        .add(&database, "rest.bin", DownloadState::Queued, None)
        .await;
    let service = start(&database, temp.path()).await;

    database.delete_download(row).await.expect("remove");

    package.wait_until_completed(&database).await;
    service.shutdown().await;
}

#[tokio::test]
async fn removing_many_files_at_once_starts_every_package_that_waited_for_one() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = open(temp.path()).await;
    let mut packages = Vec::new();
    let mut rows = Vec::new();
    for name in ["one", "two"] {
        let package = Package::new(&database, temp.path(), name).await;
        for file in ["rest.bin", "more.bin"] {
            rows.push(
                package
                    .add(&database, file, DownloadState::Queued, None)
                    .await,
            );
        }
        packages.push(package);
    }
    let service = start(&database, temp.path()).await;

    let answers = database.delete_downloads(rows).await.expect("remove");
    assert!(answers.iter().all(Result::is_ok));

    for package in &packages {
        package.wait_until_completed(&database).await;
    }
    service.shutdown().await;
}

/// The package reads `queued` again once a row beside its cancelled one is gone, though the
/// pipeline has been through it: neither the start nor a removal may run it a second time.
#[tokio::test]
async fn a_processed_package_is_not_unpacked_again() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = open(temp.path()).await;
    let package = Package::new(&database, temp.path(), "processed").await;
    let mut cancelled = Vec::new();
    for name in ["sample.bin", "extra.bin"] {
        let row = package
            .add(&database, name, DownloadState::Queued, None)
            .await;
        database
            .transition_download(row, DownloadState::Cancelled)
            .await
            .expect("cancel");
        cancelled.push(row);
    }
    run_extraction(&database, temp.path(), package.id).await;
    let before = package.steps(&database).await;
    std::fs::remove_file(package.folder.join("payload.txt")).expect("tidied by hand");
    database
        .delete_download(cancelled[0])
        .await
        .expect("remove one");
    assert_eq!(
        package.state(&database).await,
        PackageState::Queued,
        "the state alone does not say it was processed"
    );

    let last = Last::new(&database, temp.path()).await;
    let service = start(&database, temp.path()).await;
    service.sweep_settled_packages().await.expect("sweep");
    assert!(service.pending().await.is_empty(), "the sweep asked for it");
    database
        .delete_download(cancelled[1])
        .await
        .expect("remove the other");
    last.remove_and_wait(&database, &service).await;
    service.shutdown().await;

    assert!(!package.unpacked(), "the pipeline ran again");
    assert_eq!(package.steps(&database).await, before);
}

/// The link that had the turn was removed and a mirror stands ready: the scheduler queues it
/// next, so the package is not settled, it only looks it for a moment.
#[tokio::test]
async fn a_package_whose_mirror_takes_over_is_not_started() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = open(temp.path()).await;
    let package = Package::new(&database, temp.path(), "mirrored").await;
    let active = package
        .add(&database, "part.bin", DownloadState::Queued, Some("part"))
        .await;
    package
        .add(&database, "part.bin", DownloadState::Skipped, Some("part"))
        .await;
    let last = Last::new(&database, temp.path()).await;
    let service = start(&database, temp.path()).await;

    database.delete_download(active).await.expect("remove");
    last.remove_and_wait(&database, &service).await;
    service.shutdown().await;

    assert!(!package.unpacked(), "the package was started without it");
}

/// Archives of one name in different folders of an unpacked archive are all unpacked. More of
/// them than there are nested passes: one pass per folder would leave the last ones packed.
#[tokio::test]
async fn nested_archives_of_the_same_name_in_different_folders_are_all_unpacked() {
    use std::io::Write;

    let temp = tempfile::tempdir().expect("tempdir");
    let database = open(temp.path()).await;
    database
        .set_setting(
            "service.settings".to_owned(),
            serde_json::json!({ "recursive_unpack": true }),
        )
        .await
        .expect("settings");
    let package = Package::new(&database, temp.path(), "discs").await;
    let mut discs = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for disc in ["CD1", "CD2", "CD3", "CD4", "CD5"] {
        discs
            .start_file(
                format!("{disc}/data.zip"),
                zip::write::SimpleFileOptions::default(),
            )
            .expect("start member");
        discs
            .write_all(&zip_bytes(&format!("{disc}.txt"), disc.as_bytes()))
            .expect("write member");
    }
    let discs = discs.finish().expect("finish ZIP").into_inner();
    std::fs::write(package.folder.join("level1.zip"), discs).expect("archive");

    let service = start(&database, temp.path()).await;
    service
        .request(package.id, ExtractionTrigger::Manual)
        .await
        .expect("request");
    wait_until_finished(&service, package.id).await;
    service.shutdown().await;

    assert_eq!(package.state(&database).await, PackageState::Completed);
    let mut unpacked: Vec<String> = Vec::new();
    let mut folders = vec![package.folder.clone()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).expect("folder") {
            let entry = entry.expect("entry");
            if entry.path().is_dir() {
                folders.push(entry.path());
            } else {
                unpacked.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
    }
    unpacked.retain(|name| name.ends_with(".txt"));
    unpacked.sort();
    assert_eq!(
        unpacked,
        ["CD1.txt", "CD2.txt", "CD3.txt", "CD4.txt", "CD5.txt"]
    );
}

/// RD-1730-05: whoever removes a finished package does it while the pipeline has nothing for it,
/// and a request made meanwhile waits instead of slipping in between.
#[tokio::test]
async fn work_on_an_idle_package_shuts_the_pipeline_out_until_it_ended() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = open(temp.path()).await;
    let package = Package::new(&database, temp.path(), "idle").await;
    let service = start(&database, temp.path()).await;
    let mut ended = database.watch_package_work();
    ended.borrow_and_update();
    let requested = {
        let service = service.clone();
        let id = package.id;
        async move { service.request(id, ExtractionTrigger::Manual).await }
    };

    let (request,) = service
        .while_idle(package.id, async {
            let request = tokio::spawn(requested);
            // Long enough for a request that is not held back to be queued.
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(!request.is_finished(), "the request waits");
            // Handed out unawaited: it can only end once this work has.
            (request,)
        })
        .await
        .expect("nothing was due for the package");
    request.await.expect("task").expect("requested");

    tokio::time::timeout(Duration::from_secs(10), ended.changed())
        .await
        .expect("the end of the job is signalled")
        .expect("open");
    wait_until_finished(&service, package.id).await;
    service.shutdown().await;
}

#[tokio::test]
async fn work_does_not_start_while_the_pipeline_has_the_package() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = open(temp.path()).await;
    let package = Package::new(&database, temp.path(), "busy").await;
    let service = start(&database, temp.path()).await;
    // Held, as in quiet hours: the job stays queued, in memory only.
    let quiet = service.inner.config.quiet_hold.acquire();
    service
        .request(package.id, ExtractionTrigger::Manual)
        .await
        .expect("request");

    let mut ran = false;
    let answer = service
        .while_idle(package.id, async {
            ran = true;
        })
        .await;

    assert!(answer.is_none());
    assert!(!ran, "nothing ran");
    drop(quiet);
    service.shutdown().await;
}
