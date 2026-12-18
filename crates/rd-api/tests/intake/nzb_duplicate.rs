//! RD-1590-14: an NZB that is already in the download list is a duplicate, not a fault.
//!
//! The same NZB reached the LinkGrabber a second time, from an indexer search, while its first
//! arrival was already a queue package. Every "add to downloads" of the second package answered
//! `500 Internal service error`: the import is one row per NZB (by its bytes), one import is one
//! package, and the store's "already queued" refusal reached the client unmapped. The answer is
//! now `409 nzb.already_enqueued` naming the package it is in, and nothing is created twice —
//! not by a second package, not by a repeated click, not by two clicks at once.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use axum::{Router, http::StatusCode, response::IntoResponse, routing::get};
use serde_json::json;

use crate::common;
use common::{post_json, test_harness};

/// One-file NZB an indexer would answer with.
const DOCUMENT: &str = r#"<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">
  <file poster="tester" subject="release.bin">
    <groups><group>alt.binaries.test</group></groups>
    <segments><segment bytes="42" number="1">release@example</segment></segments>
  </file>
</nzb>"#;

fn nzb() -> impl IntoResponse {
    ([("content-type", "application/x-nzb")], DOCUMENT)
}

/// Two indexers answering with the same NZB, and one that fails its first answer.
async fn indexers() -> (rd_testkit::TestServer, Arc<AtomicUsize>) {
    let asked = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&asked);
    let app = Router::new()
        .route("/first/release.nzb", get(|| async { nzb() }))
        .route("/second/release.nzb", get(|| async { nzb() }))
        .route(
            "/flaky/release.nzb",
            get(move || {
                let counter = Arc::clone(&counter);
                async move {
                    if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                        StatusCode::SERVICE_UNAVAILABLE.into_response()
                    } else {
                        nzb().into_response()
                    }
                }
            }),
        );
    (rd_testkit::serve(app).await, asked)
}

/// A LinkGrabber package holding one NZB link, as an indexer search hands it over.
async fn grabber_package(harness: &common::Harness, url: String) -> rd_core::CollectorPackageId {
    let (_, packages, _) = harness
        .database
        .add_collector_batch(rd_db::NewCollectorBatch {
            package_hints: Vec::new(),
            mirror_hints: Vec::new(),
            source: rd_core::IngressSource::Manual,
            source_label: None,
            package_name: Some("Release".to_owned()),
            password: None,
            passwords: vec![None],
            category_id: None,
            priority: None,
            providers: vec![Some(rd_core::NZB_PROVIDER.to_owned())],
            file_names: vec![Some("Release".to_owned())],
            sizes: vec![None],
            requests: vec![None],
            body_refs: vec![None],
            urls: vec![url.parse().expect("url")],
            auto_check: false,
            source_attributes: Vec::new(),
        })
        .await
        .expect("batch");
    packages.first().expect("collector package").id
}

/// "Add to downloads" for one LinkGrabber package, as the LinkGrabber sends it.
async fn enqueue(
    harness: &common::Harness,
    package: rd_core::CollectorPackageId,
) -> (StatusCode, serde_json::Value) {
    post_json(
        &harness.router,
        "/api/v1/collector/packages/enqueue",
        json!({ "ids": [package], "paused": true }),
    )
    .await
}

/// The queue's Usenet packages: one NZB must be exactly one of them.
async fn usenet_packages(harness: &common::Harness) -> Vec<rd_core::PackageId> {
    harness
        .database
        .list_packages()
        .await
        .expect("packages")
        .into_iter()
        .filter(|package| package.nzb_import_id.is_some())
        .map(|package| package.id)
        .collect()
}

fn created_id(result: &serde_json::Value) -> rd_core::PackageId {
    serde_json::from_value(result["created"][0]["id"].clone()).expect("package id")
}

/// The reported case: the NZB is already queued, the second package says so and names it.
#[tokio::test]
async fn the_same_nzb_from_a_second_indexer_is_refused_with_its_package() {
    let (server, _) = indexers().await;
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    let first = grabber_package(
        &harness,
        format!("http://{}/first/release.nzb", server.addr()),
    )
    .await;
    let second = grabber_package(
        &harness,
        format!("http://{}/second/release.nzb", server.addr()),
    )
    .await;

    let (status, result) = enqueue(&harness, first).await;
    assert_eq!(status, StatusCode::CREATED, "{result}");
    let queued = created_id(&result);

    // Every attempt, not only the first: the owner clicked six times and got six `500`s.
    for attempt in 0..3 {
        let (status, refusal) = enqueue(&harness, second).await;
        assert_eq!(status, StatusCode::CONFLICT, "attempt {attempt}: {refusal}");
        assert_eq!(refusal["code"], "nzb.already_enqueued", "{refusal}");
        assert_eq!(
            refusal["params"]["package_id"],
            queued.to_string(),
            "the refusal leads to the package it is in: {refusal}"
        );
    }
    assert_eq!(usenet_packages(&harness).await, vec![queued]);
    // The duplicate stays in the LinkGrabber for the person to look at or remove; the refused
    // enqueue gave its link back rather than leaving it locked.
    let (_, candidates) = common::get_json(&harness.router, "/api/v1/collector/candidates").await;
    let left: Vec<_> = candidates
        .as_array()
        .expect("candidates")
        .iter()
        .filter(|candidate| candidate["package_id"] == second.to_string())
        .map(|candidate| candidate["state"].clone())
        .collect();
    assert_eq!(left.len(), 1, "{candidates}");
    assert_ne!(left[0], "resolving", "{candidates}");
}

/// Two clicks at once on one package: one enqueue, one refusal, never a `500`.
#[tokio::test]
async fn a_double_click_queues_the_nzb_once() {
    let (server, _) = indexers().await;
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    let package = grabber_package(
        &harness,
        format!("http://{}/first/release.nzb", server.addr()),
    )
    .await;

    let ((one, first), (two, second)) =
        tokio::join!(enqueue(&harness, package), enqueue(&harness, package));
    let mut statuses = [one, two];
    statuses.sort();
    assert_eq!(
        statuses,
        [StatusCode::CREATED, StatusCode::CONFLICT],
        "{first} / {second}"
    );
    assert_eq!(
        usenet_packages(&harness).await.len(),
        1,
        "{first} / {second}"
    );
}

/// A fetch that failed leaves nothing behind: the next attempt queues the NZB, once.
#[tokio::test]
async fn a_retry_after_a_failed_fetch_queues_the_nzb_once() {
    let (server, asked) = indexers().await;
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    let package = grabber_package(
        &harness,
        format!("http://{}/flaky/release.nzb", server.addr()),
    )
    .await;

    let (status, refusal) = enqueue(&harness, package).await;
    assert_ne!(status, StatusCode::INTERNAL_SERVER_ERROR, "{refusal}");
    assert!(!status.is_success(), "{refusal}");
    assert!(usenet_packages(&harness).await.is_empty());

    let (status, result) = enqueue(&harness, package).await;
    assert_eq!(status, StatusCode::CREATED, "{result}");
    assert_eq!(usenet_packages(&harness).await, vec![created_id(&result)]);
    assert_eq!(asked.load(Ordering::SeqCst), 2);

    // And once queued, the package is gone from the LinkGrabber: a third click finds nothing.
    let (status, gone) = enqueue(&harness, package).await;
    assert_ne!(status, StatusCode::INTERNAL_SERVER_ERROR, "{gone}");
    assert_eq!(usenet_packages(&harness).await.len(), 1);
}
