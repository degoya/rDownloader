//! Post-processing a package on request, plain and forced (audit 2026-11-25, TST-7): queued for a
//! package with a finished file, refused for one without. What the pipeline then does is
//! `rd-extract`'s own suite.

use crate::common;

use axum::http::StatusCode;
use common::{parked_harness, post_json};
use rd_core::{DownloadId, DownloadState, PackageId};
use serde_json::json;

async fn finish(harness: &common::Harness, download: DownloadId) {
    for state in [
        DownloadState::Queued,
        DownloadState::Resolving,
        DownloadState::Downloading,
        DownloadState::Verifying,
        DownloadState::Completed,
    ] {
        harness
            .database
            .transition_download(download, state)
            .await
            .expect("transition");
    }
}

/// A package of one file, run through the states up to `Completed` when `finished`.
async fn package(harness: &common::Harness, root: &std::path::Path, finished: bool) -> PackageId {
    let name = if finished { "Finished" } else { "Unfinished" };
    let download = crate::download_list::package_of(harness, root, name, 1).await[0];
    if finished {
        finish(harness, download).await;
    }
    harness
        .database
        .get_download(download)
        .await
        .expect("read")
        .expect("the row")
        .package_id
}

#[tokio::test]
async fn both_routes_queue_a_package_with_a_finished_file_and_no_other() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = parked_harness(directory.path()).await;
    let finished = package(&harness, directory.path(), true).await;
    let unfinished = package(&harness, directory.path(), false).await;

    let routes = |id: PackageId| {
        [
            format!("/api/v1/packages/{id}/extract"),
            format!("/api/v1/packages/{id}/extract/force"),
        ]
    };
    for uri in routes(finished) {
        let (status, body) = post_json(&harness.router, &uri, json!({})).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{uri}: {body}");
        assert_eq!(body["code"], "package.extract_queued", "{uri}: {body}");
    }
    for uri in routes(unfinished)
        .into_iter()
        .chain(routes(PackageId::new()))
    {
        let (status, body) = post_json(&harness.router, &uri, json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT, "{uri}: {body}");
        assert_eq!(body["code"], "package.nothing_to_extract", "{uri}: {body}");
    }
}

/// Several packages in one request: those with a finished file are queued, the others passed over.
#[tokio::test]
async fn a_selection_of_packages_queues_those_with_a_finished_file() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = parked_harness(directory.path()).await;
    let finished = package(&harness, directory.path(), true).await;
    let unfinished = package(&harness, directory.path(), false).await;
    let uri = "/api/v1/packages/extract";

    let ids = json!({ "ids": [unfinished, finished, PackageId::new()] });
    let (status, body) = post_json(&harness.router, uri, ids).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["params"]["count"], "1", "{body}");

    let (status, body) = post_json(&harness.router, uri, json!({ "ids": [unfinished] })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "package.nothing_to_extract", "{body}");
}

/// Files are chosen one by one and unpacked by package: two of one package are one job, and a
/// file that is not finished gives none (RD-1650-16).
#[tokio::test]
async fn two_finished_files_of_a_package_are_one_job_and_an_unfinished_one_none() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = parked_harness(directory.path()).await;
    let files = crate::download_list::package_of(&harness, directory.path(), "Set", 3).await;
    finish(&harness, files[0]).await;
    finish(&harness, files[1]).await;
    let uri = "/api/v1/downloads/extract";

    let ids = json!({ "ids": [files[0], files[1]] });
    let (status, body) = post_json(&harness.router, uri, ids).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["code"], "package.extract_queued", "{body}");
    assert_eq!(body["params"]["count"], "1", "{body}");

    let (status, body) = post_json(&harness.router, uri, json!({ "ids": [files[2]] })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "download.none_completed", "{body}");
}
