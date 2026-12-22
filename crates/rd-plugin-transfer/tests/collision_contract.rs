//! A name that is already taken in the package folder, for a plugin transfer that goes through
//! the queue (RD-1620-24). Named `_contract` because it drives the reference backend component,
//! which the `no-components` profile leaves out by that suffix.

mod support;

use std::{path::PathBuf, sync::Arc, time::Duration};

use rd_core::{CollisionDecision, CollisionPolicy, DownloadFile, DownloadId, DownloadState};
use rd_plugin_host::{PluginManifest, TransferBackend};
use rd_scheduler::{SchedulerConfig, SchedulerHandle};
use rd_testkit::payload;

/// What the person already has under the name.
const EXISTING: &[u8] = b"the file that was there before";
const NAME: &str = "file.bin";
const BESIDE: &str = "file (1).bin";

struct Case {
    expected: Vec<u8>,
    _server: support::Server,
    _directory: tempfile::TempDir,
    database: rd_db::Database,
    destination: PathBuf,
    id: DownloadId,
    queue: SchedulerHandle,
}

impl Case {
    /// One queued plugin transfer under `policy`; `before` lies in its folder already, and the
    /// server waits `pause` between two chunks.
    async fn start(policy: CollisionPolicy, before: Option<&[u8]>, pause: Duration) -> Self {
        let expected = payload(64_000);
        let server = support::serve(expected.clone(), 8 * 1024, pause).await;
        let port = server.address.port();
        let directory = tempfile::tempdir().expect("tempdir");
        let database = rd_db::Database::open(directory.path().join("db.sqlite"))
            .await
            .expect("database");
        let destination = directory.path().join("package");
        let package = database
            .create_package(rd_db::NewPackage {
                id: rd_core::PackageId::new(),
                name: "plugin transfer".to_owned(),
                destination: destination.display().to_string(),
                category_id: None,
                priority: Some(rd_core::DownloadPriority::default()),
                postprocess_level: None,
                script: None,
                enrichment: Vec::new(),
            })
            .await
            .expect("package");
        database
            .set_package_collision_policy(package.id, Some(policy))
            .await
            .expect("policy");
        if let Some(before) = before {
            std::fs::create_dir_all(&destination).expect("folder");
            std::fs::write(destination.join(NAME), before).expect("existing file");
        }
        let id = DownloadId::new();
        database
            .create_download(rd_db::NewDownload {
                id,
                package_id: package.id,
                source: format!("example+tcp://127.0.0.1:{port}/{NAME}")
                    .parse()
                    .expect("url"),
                file_name: NAME.to_owned(),
                total_bytes: None,
                expected_checksum: None,
                account_id: None,
                proxy_profile_id: None,
                auth_profile: rd_core::AuthProfileSelection::default(),
                initial_state: DownloadState::Queued,
                kind: rd_core::DownloadKind::Plugin,
                media: None,
                remote_credential_id: None,
                mirror_group: None,
                enrichment: Vec::new(),
                replay: None,
                secret_fragment: None,
            })
            .await
            .expect("download");
        let manifest: PluginManifest = toml::from_str(&support::manifest(port)).expect("manifest");
        let backends = rd_plugin_transfer::TransferBackends::for_test(
            vec![Arc::new(
                TransferBackend::new(manifest, &support::component()).expect("backend"),
            )],
            true,
        );
        let secrets = rd_secrets::SecretStore::open(directory.path().join("secrets"))
            .await
            .expect("secrets");
        let queue = SchedulerHandle::start(
            database.clone(),
            SchedulerConfig::for_directory(directory.path().join("fallback")),
            secrets,
            None,
            vec![rd_plugin_transfer::build(
                backends,
                database.clone(),
                Vec::new(),
            )],
        )
        .await
        .expect("queue");
        Self {
            expected,
            _server: server,
            _directory: directory,
            database,
            destination,
            id,
            queue,
        }
    }

    async fn row(&self) -> DownloadFile {
        self.database
            .get_download(self.id)
            .await
            .expect("read")
            .expect("row")
    }

    /// The row once its attempt has ended: completed, failed or waiting for an answer.
    async fn ended(&self) -> DownloadFile {
        tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let row = self.row().await;
                if matches!(
                    row.state,
                    DownloadState::Completed | DownloadState::Failed | DownloadState::Blocked
                ) {
                    return row;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the attempt ended")
    }

    fn content(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.destination.join(name)).unwrap_or_else(|error| panic!("{name}: {error}"))
    }

    async fn assert_no_pin(&self) {
        let pin = self.database.plugin_transfer(self.id).await.expect("read");
        assert!(pin.is_none(), "a completed transfer keeps its resume state");
    }
}

#[tokio::test]
async fn a_plugin_transfer_files_its_download_beside_the_existing_file() {
    let case = Case::start(CollisionPolicy::Rename, Some(EXISTING), Duration::ZERO).await;
    let row = case.ended().await;
    assert_eq!(row.state, DownloadState::Completed, "{row:?}");
    assert_eq!(row.file_name, BESIDE);
    assert_eq!(
        case.content(NAME),
        EXISTING,
        "the existing file was replaced"
    );
    assert!(case.content(BESIDE) == case.expected);
    case.assert_no_pin().await;
    case.queue.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn a_plugin_transfer_replaces_a_file_only_on_record() {
    let case = Case::start(CollisionPolicy::Overwrite, Some(EXISTING), Duration::ZERO).await;
    let row = case.ended().await;
    assert_eq!(row.state, DownloadState::Completed, "{row:?}");
    assert_eq!(row.file_name, NAME);
    assert!(case.content(NAME) == case.expected);
    let audited = case.database.count_audit_records().await.expect("audit");
    assert_eq!(audited, 1, "no overwrite without its record");
    case.assert_no_pin().await;
    case.queue.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn a_plugin_transfer_leaves_a_skipped_file_out() {
    let case = Case::start(CollisionPolicy::Skip, Some(EXISTING), Duration::ZERO).await;
    let row = case.ended().await;
    assert_eq!(row.state, DownloadState::Failed, "{row:?}");
    let code = row.last_error.and_then(|failure| failure.code);
    assert_eq!(code.as_deref(), Some(rd_core::CODE_COLLISION_SKIPPED));
    assert_eq!(case.content(NAME), EXISTING);
    case.queue.shutdown().await.expect("shutdown");
}

/// The name is taken while the bytes arrive. The question comes at the end, and the answer uses
/// the file that is there: the server is not asked for it a second time.
#[tokio::test]
async fn an_answer_after_the_transfer_uses_the_file_that_was_fetched() {
    let case = Case::start(CollisionPolicy::Ask, None, Duration::from_millis(50)).await;
    let part = case
        .destination
        .join(".rdownloader")
        .join(format!("{}.part", case.id));
    tokio::time::timeout(Duration::from_secs(60), async {
        while rd_files::existing_bytes(&part).await == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the transfer began");
    std::fs::write(case.destination.join(NAME), EXISTING).expect("existing file");

    let row = case.ended().await;
    assert_eq!(row.state, DownloadState::Blocked, "{row:?}");
    assert_eq!(case.content(NAME), EXISTING);
    // Bytes a second transfer would write over: they are still there at the end.
    let mut marked = case.expected.clone();
    marked[0] ^= 0xff;
    std::fs::write(&part, &marked).expect("mark the fetched file");

    let decided = case
        .database
        .decide_collision_prompt(case.id, CollisionDecision::Rename)
        .await;
    assert!(decided.expect("decision"), "the question is a row");
    case.queue.resume(case.id).await.expect("resume");
    let row = case.ended().await;
    assert_eq!(row.state, DownloadState::Completed, "{row:?}");
    assert_eq!(case.content(NAME), EXISTING);
    assert!(case.content(BESIDE) == marked, "the file was fetched again");
    case.assert_no_pin().await;
    case.queue.shutdown().await.expect("shutdown");
}
