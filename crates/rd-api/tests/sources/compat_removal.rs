//! Sonarr and Radarr take a finished torrent away, its files with it (RD-1780-01): only one they
//! handed over, only once it no longer seeds, and only while the setting allows it. And what
//! `torrents/add` answers when the torrent is fine but is not taken.

use axum::http::StatusCode;
use rd_core::{ByteCount, DownloadState, PackageState, TorrentFileEntry, TorrentMetadataInfo};
use serde_json::json;

use crate::{
    common,
    compat_shared_category::{HASH, add_torrent, call, harness, request},
};
use common::API_BEARER;

const PAYLOAD: &[u8] = b"payload";

struct Loaded {
    harness: common::Harness,
    _directory: tempfile::TempDir,
    package: rd_core::PackageId,
    file: std::path::PathBuf,
}

/// A torrent Sonarr handed over, its file on disk, in `state`: completed or seeding.
async fn loaded(state: DownloadState) -> Loaded {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = harness(directory.path()).await;
    let package = add_torrent(&harness).await;
    let row = harness
        .database
        .downloads_for_package(package)
        .await
        .expect("files")
        .remove(0);
    let length = ByteCount::new(PAYLOAD.len() as u64).expect("length");
    harness
        .database
        .update_download_torrent_state(row.id, move |stored| {
            stored.metadata = Some(TorrentMetadataInfo {
                info_hash: HASH.to_owned(),
                name: "Shared.Show.S01E02.mkv".to_owned(),
                total_bytes: length,
                piece_length: 16_384,
                piece_count: 1,
                private: false,
                files: vec![TorrentFileEntry {
                    index: 0,
                    path: vec!["Shared.Show.S01E02.mkv".to_owned()],
                    length,
                }],
                trackers: Vec::new(),
                web_seeds: Vec::new(),
            });
            Ok::<_, std::convert::Infallible>(())
        })
        .await
        .expect("metadata")
        .expect("infallible");
    for step in [DownloadState::Resolving, DownloadState::Downloading] {
        harness
            .database
            .transition_download(row.id, step)
            .await
            .expect("transition");
    }
    // Settled before the file is, as in `package_delete`: nothing is pending when the delete asks.
    harness
        .database
        .set_package_state(package, PackageState::Completed, None, None, None)
        .await
        .expect("package completed");
    let last: &[DownloadState] = if state == DownloadState::Seeding {
        &[DownloadState::Seeding]
    } else {
        &[DownloadState::Verifying, DownloadState::Completed]
    };
    for step in last {
        harness
            .database
            .transition_download(row.id, *step)
            .await
            .expect("transition");
    }
    if state == DownloadState::Completed {
        // The file's last step reopens the package; post-processing closes it in a running service.
        harness
            .database
            .set_package_state(package, PackageState::Completed, None, None, None)
            .await
            .expect("package completed again");
    }
    let folder = harness
        .database
        .get_package(package)
        .await
        .expect("read")
        .expect("package")
        .destination;
    std::fs::create_dir_all(&folder).expect("folder");
    let file = std::path::Path::new(&folder).join("Shared.Show.S01E02.mkv");
    std::fs::write(&file, PAYLOAD).expect("payload");
    Loaded {
        harness,
        _directory: directory,
        package,
        file,
    }
}

impl Loaded {
    async fn info(&self) -> serde_json::Value {
        let listing = call(
            &self.harness,
            request("GET", "/api/v2/torrents/info", None, Vec::new()),
        )
        .await;
        listing[0].clone()
    }

    async fn delete(&self, delete_files: bool) -> (StatusCode, String) {
        let form = format!("hashes={HASH}&deleteFiles={delete_files}").into_bytes();
        let (status, _, body) = common::send_text(
            &self.harness.router,
            request(
                "POST",
                "/api/v2/torrents/delete",
                Some("application/x-www-form-urlencoded"),
                form,
            ),
        )
        .await;
        (status, body)
    }

    async fn is_listed(&self) -> bool {
        self.harness
            .database
            .get_package(self.package)
            .await
            .expect("read")
            .is_some()
    }

    async fn deletions(&self) -> Vec<rd_db::AuditRecord> {
        let records = self
            .harness
            .database
            .query_audit_records(&rd_db::AuditQuery {
                limit: 50,
                ..rd_db::AuditQuery::default()
            })
            .await
            .expect("audit");
        records
            .into_iter()
            .filter(|record| record.action == rd_core::AuditAction::PackageDeleted)
            .collect()
    }
}

#[tokio::test]
async fn a_finished_torrent_goes_with_its_file_and_the_audit_names_the_client() {
    let loaded = loaded(DownloadState::Completed).await;
    let added = loaded.file.with_file_name("notes.txt");
    std::fs::write(&added, b"added by hand").expect("added file");
    let info = loaded.info().await;
    assert_eq!(info["state"], "pausedUP", "{info}");
    assert_eq!(info["ratio_limit"], 0, "{info}");

    let (status, body) = loaded.delete(true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!loaded.is_listed().await);
    assert!(!loaded.file.exists(), "the finished file stayed");
    assert!(added.exists(), "a file added by hand went");

    let records = loaded.deletions().await;
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(records[0].actor_kind, rd_core::AuditActorKind::Token);
    assert_eq!(records[0].via, rd_core::AuditChannel::Compat);
    let detail = |name: &str| records[0].details.get(name).map(String::as_str);
    assert_eq!(detail("delete_files"), Some("true"));
    assert_eq!(detail("client"), Some("qbittorrent"));
}

#[tokio::test]
async fn a_seeding_torrent_is_refused_and_keeps_everything() {
    let loaded = loaded(DownloadState::Seeding).await;
    let info = loaded.info().await;
    assert_eq!(info["state"], "uploading", "{info}");
    assert_eq!(info["ratio_limit"], -1, "{info}");

    let (status, body) = loaded.delete(true).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert!(body.contains("seeding"), "{body}");
    assert!(loaded.is_listed().await);
    assert!(loaded.file.exists());
}

#[tokio::test]
async fn without_delete_files_the_file_stays() {
    let loaded = loaded(DownloadState::Completed).await;
    let (status, body) = loaded.delete(false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!loaded.is_listed().await);
    assert!(loaded.file.exists());
}

#[tokio::test]
async fn with_the_setting_off_a_finished_file_stays_and_no_goal_is_reported() {
    let loaded = loaded(DownloadState::Completed).await;
    let router = &loaded.harness.router;
    let (_, mut settings) = common::get_with_bearer(router, "/api/v1/settings", API_BEARER).await;
    assert_eq!(settings["client_torrent_removal"], true, "the default");
    settings["client_torrent_removal"] = json!(false);
    let (status, answer) =
        common::put_with_bearer(router, "/api/v1/settings", API_BEARER, settings).await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    let info = loaded.info().await;
    assert_eq!(info["ratio_limit"], -1, "{info}");
    let (status, body) = loaded.delete(true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!loaded.is_listed().await);
    assert!(loaded.file.exists());
}

#[tokio::test]
async fn a_torrent_nobody_handed_over_keeps_its_file() {
    let loaded = loaded(DownloadState::Completed).await;
    let row = loaded
        .harness
        .database
        .downloads_for_package(loaded.package)
        .await
        .expect("files")
        .remove(0);
    loaded
        .harness
        .database
        .update_download_torrent_state(row.id, |stored| {
            stored.handed_over = false;
            Ok::<_, std::convert::Infallible>(())
        })
        .await
        .expect("state")
        .expect("infallible");

    assert_eq!(loaded.info().await["ratio_limit"], -1);
    let (status, body) = loaded.delete(true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!loaded.is_listed().await);
    assert!(loaded.file.exists());
}

#[tokio::test]
async fn the_same_torrent_handed_over_twice_is_queued_once() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = harness(directory.path()).await;
    let first = add_torrent(&harness).await;
    let second = add_torrent(&harness).await;
    assert_eq!(first, second);
    let packages = harness.database.list_packages().await.expect("packages");
    assert_eq!(packages.len(), 1, "{packages:?}");
}

/// A full target is no broken torrent: the answer says what is wrong, and nothing is left behind.
#[tokio::test]
async fn a_full_target_is_named_instead_of_calling_the_torrent_invalid() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = harness(directory.path()).await;
    let router = &harness.router;
    let root = harness
        .database
        .list_storage_roots()
        .await
        .expect("roots")
        .into_iter()
        .find(|root| root.name == "tv root")
        .expect("the category's root");
    let (status, answer) = common::put_with_bearer(
        router,
        &format!("/api/v1/storage-roots/{}", root.id),
        API_BEARER,
        json!({
            "name": root.name,
            "path": root.path,
            "is_default": false,
            // No temporary directory has this much room.
            "minimum_free_bytes": (1_u64 << 62).to_string(),
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let id = root.id.to_string();
    let id = id.as_str();
    common::eventually(common::WAIT, "the root is blocked", || async move {
        let (_, capacity) =
            common::get_with_bearer(router, "/api/v1/storage/capacity", API_BEARER).await;
        capacity["roots"]
            .as_array()?
            .iter()
            .any(|entry| entry["storage_root_id"] == id && entry["blocked"] == true)
            .then_some(())
    })
    .await;

    let form = format!("urls=magnet%3A%3Fxt%3Durn%3Abtih%3A{HASH}&category=tv").into_bytes();
    let (status, _, body) = common::send_text(
        router,
        request(
            "POST",
            "/api/v2/torrents/add",
            Some("application/x-www-form-urlencoded"),
            form,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(!body.contains("not valid"), "{body}");
    assert!(!body.is_empty());
    let packages = harness.database.list_packages().await.expect("packages");
    assert!(packages.is_empty(), "{packages:?}");
}

/// A folder that cannot be written is no lack of peers: `stalledDL` sent the user looking there.
#[tokio::test]
async fn a_torrent_whose_attempt_failed_reads_as_an_error() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = harness(directory.path()).await;
    let package = add_torrent(&harness).await;
    let row = harness
        .database
        .downloads_for_package(package)
        .await
        .expect("files")
        .remove(0);
    for step in [DownloadState::Resolving, DownloadState::Downloading] {
        harness
            .database
            .transition_download(row.id, step)
            .await
            .expect("transition");
    }
    let later = rd_core::Timestamp::now() + jiff::SignedDuration::from_hours(1);
    let failed = harness
        .database
        .record_failure(
            row.id,
            rd_core::Failure::new(
                rd_core::FailureKind::Transient {
                    retry_after_seconds: None,
                },
                "Permission denied",
            ),
            Some(later),
        )
        .await
        .expect("failure");
    assert_eq!(failed.state, DownloadState::RetryWait);

    let listing = call(
        &harness,
        request("GET", "/api/v2/torrents/info", None, Vec::new()),
    )
    .await;
    assert_eq!(listing[0]["state"], "error", "{listing}");
}
