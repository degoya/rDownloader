//! Deleting packages with their finished files, or without them (RD-1530-02).
//!
//! Without `delete_files` a package leaves the list and its finished files stay in the
//! destination folder, as since RD-107-07; with it every file of the package goes from disk.
//! Both routes are held, the single `DELETE` and the bulk `POST`. The scheduler is parked and
//! the files' lifecycle written by hand, as `clear_list` does. Only the package's own files go,
//! and a busy package refuses a bulk delete before anything goes (RD-1540-05).

use crate::common;

use axum::http::StatusCode;
use rd_core::{DownloadState, PackageState};
use serde_json::json;

/// A package whose one file finished, with its payload on disk; answers `(package id, payload)`.
async fn finished_package(harness: &common::Harness, name: &str) -> (String, std::path::PathBuf) {
    let file = format!("{name}.bin");
    let (status, created) = common::post_json(
        &harness.router,
        "/api/v1/downloads",
        json!({ "url": format!("https://example.invalid/{file}"), "package_name": name }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id: rd_core::DownloadId = created["id"]
        .as_str()
        .expect("id")
        .parse()
        .expect("download id");
    let row = harness
        .database
        .get_download(id)
        .await
        .expect("read")
        .expect("the file");
    let package = harness
        .database
        .get_package(row.package_id)
        .await
        .expect("read")
        .expect("the package");
    for state in [
        DownloadState::Resolving,
        DownloadState::Downloading,
        DownloadState::Verifying,
    ] {
        harness
            .database
            .transition_download(id, state)
            .await
            .expect("transition");
    }
    // Settled before the file completes, for the reason `clear_list` gives: the completion
    // listener then asks the pipeline for nothing, and nothing is pending when the delete asks.
    harness
        .database
        .set_package_state(row.package_id, PackageState::Completed, None, None, None)
        .await
        .expect("package completed");
    harness
        .database
        .transition_download(id, DownloadState::Completed)
        .await
        .expect("completed");
    let folder = std::path::PathBuf::from(&package.destination);
    std::fs::create_dir_all(&folder).expect("folder");
    let payload = folder.join(&file);
    std::fs::write(&payload, b"payload").expect("payload");
    (row.package_id.to_string(), payload)
}

async fn audited_delete_files(harness: &common::Harness) -> Vec<String> {
    let records = harness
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
        .map(|record| {
            record
                .details
                .get("delete_files")
                .cloned()
                .unwrap_or_default()
        })
        .collect()
}

#[tokio::test]
async fn delete_files_takes_the_finished_files_from_disk() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    let (single, single_payload) = finished_package(&harness, "Single").await;
    let (first, first_payload) = finished_package(&harness, "First").await;
    let (second, second_payload) = finished_package(&harness, "Second").await;

    let (status, body) = common::delete_json(
        &harness.router,
        &format!("/api/v1/packages/{single}?delete_files=true"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = common::post_json(
        &harness.router,
        "/api/v1/packages/delete",
        json!({ "ids": [first, second], "delete_files": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["code"], "package.bulk_removed", "{body}");

    let (_, packages) = common::get_json(&harness.router, "/api/v1/packages").await;
    assert_eq!(packages, json!([]), "every package left the list");
    for payload in [single_payload, first_payload, second_payload] {
        assert!(!payload.exists(), "{} is deleted", payload.display());
    }
    assert_eq!(audited_delete_files(&harness).await, ["true"; 3]);
}

#[tokio::test]
async fn without_delete_files_the_finished_files_stay() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    let (single, single_payload) = finished_package(&harness, "Single").await;
    let (first, first_payload) = finished_package(&harness, "First").await;
    let (second, second_payload) = finished_package(&harness, "Second").await;

    let (status, body) =
        common::delete_json(&harness.router, &format!("/api/v1/packages/{single}")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = common::post_json(
        &harness.router,
        "/api/v1/packages/delete",
        json!({ "ids": [first, second] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["code"], "package.bulk_removed", "{body}");

    let (_, packages) = common::get_json(&harness.router, "/api/v1/packages").await;
    assert_eq!(packages, json!([]), "every package left the list");
    for payload in [single_payload, first_payload, second_payload] {
        assert!(payload.exists(), "{} stays", payload.display());
    }
    assert_eq!(audited_delete_files(&harness).await, ["false"; 3]);
}

/// A paused file of one package, as the LinkGrabber hands it over.
pub(super) fn file_spec(name: &str) -> rd_scheduler::FileSpec {
    rd_scheduler::FileSpec {
        source: format!("https://example.invalid/{name}")
            .parse()
            .expect("url"),
        file_name: name.to_owned(),
        size: None,
        account_id: None,
        proxy_profile_id: None,
        auth_profile: rd_core::AuthProfileSelection::default(),
        kind: rd_core::DownloadKind::Http,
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

/// RD-1540-05: the collision rule "skip" left `taken.bin` failed under the name of the file
/// that was already there. "Delete files" takes the package's finished `own.bin` and leaves the
/// stranger's `taken.bin`.
#[tokio::test]
async fn delete_files_leaves_the_file_a_skipped_row_is_named_after() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    let (package, files) = harness
        .scheduler
        .enqueue_package(
            rd_scheduler::PackageSpec {
                name: "Collided".to_owned(),
                destination: directory.path().join("storage"),
                category_id: None,
                priority: Some(rd_core::DownloadPriority::default()),
                password: None,
                start_paused: true,
                postprocess_level: None,
                script: None,
                enrichment: Vec::new(),
            },
            vec![file_spec("taken.bin"), file_spec("own.bin")],
        )
        .await
        .expect("enqueue");
    let [skipped, own] = files.as_slice() else {
        panic!("two files");
    };
    let folder = std::path::PathBuf::from(&package.destination);
    std::fs::create_dir_all(&folder).expect("folder");
    let stranger = folder.join("taken.bin");
    let payload = folder.join("own.bin");
    std::fs::write(&stranger, b"somebody else's").expect("stranger");
    std::fs::write(&payload, b"payload").expect("payload");
    for id in [skipped.id, own.id] {
        harness
            .database
            .transition_download(id, DownloadState::Downloading)
            .await
            .expect("downloading");
    }
    harness
        .database
        .record_failure(
            skipped.id,
            rd_core::Failure::coded(
                rd_core::FailureKind::Permanent,
                rd_core::CODE_COLLISION_SKIPPED,
                "the file name is taken and the collision policy is skip".to_owned(),
            ),
            None,
        )
        .await
        .expect("skipped");
    harness
        .database
        .set_package_state(package.id, PackageState::Completed, None, None, None)
        .await
        .expect("package settled");
    for state in [DownloadState::Verifying, DownloadState::Completed] {
        harness
            .database
            .transition_download(own.id, state)
            .await
            .expect("completed");
    }

    let (status, body) = common::delete_json(
        &harness.router,
        &format!("/api/v1/packages/{}?delete_files=true", package.id),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!payload.exists(), "the package's finished file stayed");
    assert_eq!(
        std::fs::read(&stranger).expect("the stranger's file stayed"),
        b"somebody else's"
    );
}

/// RD-1540-05: a busy package in the middle of a bulk delete refused the request after the
/// packages before it had gone, files and all, with no audit record. Every package is asked
/// first now: the 409 leaves the finished one in place.
#[tokio::test]
async fn a_busy_package_refuses_the_bulk_delete_before_anything_goes() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    let (finished, payload) = finished_package(&harness, "Finished").await;
    let (status, created) = common::post_json(
        &harness.router,
        "/api/v1/downloads",
        json!({ "url": "https://example.invalid/busy.bin", "package_name": "Busy" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let waiting: rd_core::DownloadId = created["id"]
        .as_str()
        .expect("id")
        .parse()
        .expect("download id");
    let busy = harness
        .database
        .get_download(waiting)
        .await
        .expect("read")
        .expect("the waiting file")
        .package_id;

    let (status, body) = common::post_json(
        &harness.router,
        "/api/v1/packages/delete",
        json!({ "ids": [&finished, busy.to_string()], "delete_files": true }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "package.members_active", "{body}");
    let (_, packages) = common::get_json(&harness.router, "/api/v1/packages").await;
    let listed = packages
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(|package| package["id"].as_str())
        .collect::<Vec<_>>();
    assert!(listed.contains(&finished.as_str()), "{packages}");
    assert!(payload.exists(), "the finished package's file was deleted");
    assert!(
        audited_delete_files(&harness).await.is_empty(),
        "a refused request recorded a deletion"
    );
}

/// RD-1640-07: the files of a package go in one step, and what is left is as if they had gone
/// one by one: the package keeps its state, its history entry stays the one it had, one event
/// names the files that went and the package that is still there, and a file that is being
/// unpacked refuses for itself alone. Its data and a stranger's stay, the others' go.
#[tokio::test]
async fn the_files_of_a_package_go_together_and_a_busy_one_stays() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    let (package, files) = harness
        .scheduler
        .enqueue_package(
            rd_scheduler::PackageSpec {
                name: "Together".to_owned(),
                destination: directory.path().join("storage"),
                category_id: None,
                priority: Some(rd_core::DownloadPriority::default()),
                password: None,
                start_paused: true,
                postprocess_level: None,
                script: None,
                enrichment: Vec::new(),
            },
            ["busy.bin", "done.bin", "paused.bin"]
                .map(file_spec)
                .to_vec(),
        )
        .await
        .expect("enqueue");
    let [busy, done, paused] = files.as_slice() else {
        panic!("three files");
    };
    let folder = std::path::PathBuf::from(&package.destination);
    std::fs::create_dir_all(&folder).expect("folder");
    // `paused.bin` is somebody else's: the row never finished.
    for name in ["busy.bin", "done.bin", "paused.bin", "paused.f137.bin.part"] {
        std::fs::write(folder.join(name), b"data").expect("file");
    }
    harness
        .database
        .set_package_state(package.id, PackageState::Completed, None, None, None)
        .await
        .expect("package settled");
    for (id, last) in [
        (busy.id, DownloadState::Extracting),
        (done.id, DownloadState::Completed),
    ] {
        for state in [DownloadState::Downloading, DownloadState::Verifying, last] {
            harness
                .database
                .transition_download(id, state)
                .await
                .expect("transition");
        }
    }
    let history = || async {
        let page = harness
            .database
            .list_download_history(&rd_db::HistoryQuery::default())
            .await
            .expect("history");
        serde_json::to_value(page.entries).expect("json")
    };
    let before = history().await;
    let state_before = harness
        .database
        .get_package(package.id)
        .await
        .expect("read")
        .expect("package")
        .state;
    let mut events = harness.database.subscribe();

    let (status, body) = common::delete_json(
        &harness.router,
        &format!(
            "/api/v1/packages/{}?force=true&delete_files=true",
            package.id
        ),
    )
    .await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "package.files_remove_failed", "{body}");
    let detail = body["params"]["detail"].as_str().expect("detail");
    assert!(detail.starts_with("busy.bin: "), "{body}");
    for (name, stays) in [
        ("busy.bin", true),
        ("done.bin", false),
        ("paused.bin", true),
        ("paused.f137.bin.part", false),
    ] {
        assert_eq!(folder.join(name).exists(), stays, "{name}");
    }
    let left = harness.database.list_downloads().await.expect("list");
    assert_eq!(
        left.iter().map(|file| file.id).collect::<Vec<_>>(),
        [busy.id]
    );
    let state_after = harness
        .database
        .get_package(package.id)
        .await
        .expect("read")
        .expect("the package stays with its file")
        .state;
    assert_eq!(state_after, state_before);
    assert_eq!(history().await, before);

    let mut removals = Vec::new();
    while let Ok(event) = events.try_recv() {
        assert_ne!(
            event.kind,
            rd_core::EventKind::PackageState,
            "{:?}",
            event.payload
        );
        if event.payload["removed"] == true {
            removals.push(event.payload.clone());
        }
    }
    assert_eq!(removals.len(), 1, "announced together: {removals:?}");
    assert_eq!(removals[0]["count"], 2);
    assert_eq!(removals[0]["download_ids"], json!([done.id, paused.id]));
    assert_eq!(removals[0]["package_ids"], json!([package.id]));
}
