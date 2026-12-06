//! Deleting packages with their finished files, or without them (RD-1530-02).
//!
//! Without `delete_files` a package leaves the list and its finished files stay in the
//! destination folder, as since RD-107-07; with it every file of the package goes from disk.
//! Both routes are held, the single `DELETE` and the bulk `POST`. The scheduler is parked and
//! the files' lifecycle written by hand, as `clear_list` does.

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
