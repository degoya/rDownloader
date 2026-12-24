//! A DLC of any size up to the link-file bound arrives whole (RD-1610-04).
//!
//! The import used to borrow the capture batch's bound of 100 links, so every container with
//! more files was refused as a whole. These tests build a synthetic container in the test, with
//! made-up links under `example.invalid`, and point the import at a stand-in for the decryption
//! service on the loopback interface: nothing reaches a real service.

use crate::common;

use std::sync::atomic::Ordering;

use axum::http::StatusCode;
use common::{Upload, test_router};

/// The DLC import route, with a `.dlc` file.
const DLC: Upload<'static> = Upload {
    uri: "/api/v1/dlc/import",
    file_name: "release.dlc",
    part_type: "application/x-dlc",
};

/// Imports a synthetic container of `links` files; the status, the body and the service calls.
async fn import(links: usize) -> (StatusCode, serde_json::Value, usize) {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let urls: Vec<String> = (0..links)
        .map(|index| format!("https://files.example.invalid/release/part{index:04}.rar"))
        .collect();
    let container = common::dlc_container(&urls);
    let (server, calls) = common::decryption_service().await;
    common::use_decryption_service(&router, &server).await;
    let (status, body) = common::import(&router, DLC, &container).await;
    // `directory` holds the database and lives until here, past every request above.
    (status, body, calls.load(Ordering::SeqCst))
}

#[tokio::test]
async fn every_file_of_a_container_reaches_the_linkgrabber() {
    for links in [50, 100, 101, 150, 500] {
        let (status, body, calls) = import(links).await;
        assert_eq!(status, StatusCode::CREATED, "{links} links: {body}");
        assert_eq!(calls, 1, "{links} links: one call to the service");
        assert_eq!(
            body["candidates"].as_array().map(Vec::len),
            Some(links),
            "{links} links: every file is a candidate"
        );
    }
}

#[tokio::test]
async fn a_container_takes_as_many_links_as_a_link_file() {
    let (status, body, _) = import(2_000).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["candidates"].as_array().map(Vec::len), Some(2_000));

    let (status, body, calls) = import(2_001).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "rdlinks.links_limit", "{body}");
    assert_eq!(body["params"]["max"], "2000", "{body}");
    assert_eq!(calls, 1, "the bound is checked after decryption");
}
