//! RD-1530-02 over MCP: `delete_packages` with `delete_files` takes the finished files of the
//! packages from disk, after the question RD-1190-21 asks first; without it they stay in the
//! destination folder and nothing is asked.
//!
//! The scheduler is parked and the file's lifecycle written by hand, as the queue suites do: a
//! running supervisor would race the test for the row.

use axum::http::StatusCode;
use rd_core::{DownloadState, PackageState};
use serde_json::json;

use super::{API_BEARER, handshake, ok};
use crate::common;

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
    // Settled before the file completes, so the completion listener asks the pipeline for
    // nothing and no extraction is pending when the tool asks.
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

#[tokio::test]
async fn delete_packages_takes_the_finished_files_only_with_delete_files() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    let (kept, kept_payload) = finished_package(&harness, "Kept").await;
    let (deleted, deleted_payload) = finished_package(&harness, "Deleted").await;
    let session = handshake(&harness.router, API_BEARER).await;

    let answer = ok(
        &harness.router,
        &session,
        "delete_packages",
        json!({ "ids": [kept] }),
    )
    .await;
    assert_eq!(answer["removed_packages"], 1, "{answer}");
    assert!(kept_payload.exists(), "without delete_files the file stays");

    let asked = ok(
        &harness.router,
        &session,
        "delete_packages",
        json!({ "ids": [deleted], "delete_files": true }),
    )
    .await;
    assert_eq!(asked["confirmation_required"], true, "{asked}");
    assert!(
        deleted_payload.exists(),
        "a call without the code deletes nothing"
    );
    let code = asked["confirmation"].as_str().expect("a code").to_owned();
    let done = ok(
        &harness.router,
        &session,
        "delete_packages",
        json!({ "ids": [deleted], "delete_files": true, "confirmed": true, "confirmation": code }),
    )
    .await;
    assert_eq!(done["removed_packages"], 1, "{done}");
    assert!(
        !deleted_payload.exists(),
        "delete_files takes the finished file from disk"
    );
    assert!(
        harness
            .database
            .list_packages()
            .await
            .expect("packages")
            .is_empty(),
        "both packages left the list"
    );
}
