//! The container import endpoint, across the formats that do not need the network.
//!
//! A DLC and a CCF can only be opened by an online service, so they are covered by their
//! refusal paths in `dlc.rs`. RSDF and plain link lists are opened locally, which is what
//! makes them testable end to end.
//!
//! The rule for links by where they come from (RD-1190-18) is tested for every format, DLC and
//! CCF through a stand-in for the service: uploaded in a session, by an API token, and dropped
//! into a watched folder (RD-1650-09). `capture_container.rs` has the capture door and
//! `mcp/address_rule.rs` the MCP tool.

use crate::common;

use std::time::Duration;

use axum::{
    body::Body,
    http::{StatusCode, header},
};
use common::{Upload, get_json, post_json, test_router};

/// The generic container import; the file name decides the format.
const CONTAINERS: Upload<'static> = Upload {
    uri: "/api/v1/containers/import",
    file_name: "release.txt",
    part_type: "application/octet-stream",
};

#[tokio::test]
async fn a_link_list_becomes_packages_without_touching_the_network() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;

    let (status, body) = common::import(&router, CONTAINERS.named("release.txt"), b"[Season 1]\nhttps://example.invalid/e01.bin\n; a comment\nhttps://example.invalid/e02.bin\n",
    )
    .await;

    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["format"], "text", "{body}");
    assert_eq!(
        body["candidates"].as_array().map(Vec::len),
        Some(2),
        "{body}"
    );

    let (_, packages) = get_json(&router, "/api/v1/collector/packages").await;
    let names: Vec<&str> = packages
        .as_array()
        .expect("packages")
        .iter()
        .filter_map(|package| package["name"].as_str())
        .collect();
    assert!(
        names.contains(&"Season 1"),
        "the heading names the package: {packages}"
    );
}

#[tokio::test]
async fn a_list_without_a_heading_is_named_after_the_file() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;

    let (status, body) = common::import(
        &router,
        CONTAINERS.named("My Links.txt"),
        b"https://example.invalid/a.bin\n",
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (_, packages) = get_json(&router, "/api/v1/collector/packages").await;
    assert_eq!(packages[0]["name"], "My Links", "{packages}");
}

#[tokio::test]
async fn an_extension_the_build_does_not_read_is_refused_with_its_code() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;

    let (status, body) = common::import(
        &router,
        CONTAINERS.named("notes.md"),
        b"https://example.invalid/a.bin\n",
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "container.format_unknown");
}

#[tokio::test]
async fn a_container_holding_nothing_says_so_rather_than_reporting_success() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;

    let (status, body) = common::import(
        &router,
        CONTAINERS.named("empty.txt"),
        b"; only a comment\n",
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "dlc.no_links", "{body}");
}

#[tokio::test]
async fn an_rsdf_that_cannot_be_read_is_refused_rather_than_imported() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;

    // Valid hex and valid base64, but not this format's encryption.
    let body_hex = hex::encode("EREREREREREREREREREREQ==");
    let (status, body) = common::import(
        &router,
        CONTAINERS.named("broken.rsdf"),
        body_hex.as_bytes(),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "container.file_invalid", "{body}");
}

#[tokio::test]
async fn the_original_dlc_route_still_answers() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let (status, _) = common::import(
        &router,
        Upload {
            uri: "/api/v1/dlc/import",
            file_name: "release.dlc",
            part_type: "application/octet-stream",
        },
        b"nonsense",
    )
    .await;

    // The feature ships switched off, which the alias has to report exactly as it always did.
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// The formats the import route takes, `.rdlinks` first: the others follow its rule.
const FORMATS: [&str; 6] = ["rdlinks", "dlc", "ccf", "rsdf", "crawljob", "txt"];

/// A person's own container may name their home network, whatever its format, and never this
/// machine.
#[tokio::test]
async fn links_of_an_uploaded_container_follow_the_rule_of_the_persons_own_document() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let (server, _) = common::decryption_service().await;
    common::use_decryption_service(&harness.router, &server).await;

    for format in FORMATS {
        let name = format!("release.{format}");
        let content = common::container_with_inner_addresses(format);
        let (status, body) =
            common::import(&harness.router, CONTAINERS.named(&name), &content).await;
        assert_eq!(status, StatusCode::CREATED, "{format}: {body}");
        assert_eq!(
            body["candidates"].as_array().map(Vec::len),
            Some(2),
            "{format}: {body}"
        );
    }
    common::assert_links_follow_the_rule(&harness, &FORMATS, true).await;
}

/// A token is a program: a container it uploads keeps to the public internet.
#[tokio::test]
async fn links_of_a_container_an_api_token_uploads_keep_to_the_public_internet() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let (server, _) = common::decryption_service().await;
    common::use_decryption_service(&harness.router, &server).await;
    // A switched-off login makes every local caller the administrator, bearer or not.
    harness.state.access.auth.set_disabled(false);

    for format in FORMATS {
        let (content_type, body) = common::multipart(
            &format!("release.{format}"),
            CONTAINERS.part_type,
            &common::container_with_inner_addresses(format),
        );
        let request = common::request_to("POST", CONTAINERS.uri)
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", common::API_BEARER),
            )
            .header(header::CONTENT_TYPE, content_type)
            .body(Body::from(body))
            .expect("request");
        let (status, body) = common::send(&harness.router, request).await;
        assert_eq!(status, StatusCode::CREATED, "{format}: {body}");
    }
    common::assert_links_follow_the_rule(&harness, &FORMATS, false).await;
}

/// A watched folder is the person's own hand. It takes no `.txt` and no `.crawljob`.
#[tokio::test]
async fn links_of_a_container_in_a_watched_folder_follow_the_rule_of_the_persons_own_document() {
    const DROPPED: [&str; 4] = ["rdlinks", "dlc", "ccf", "rsdf"];
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let (server, _) = common::decryption_service().await;
    common::use_decryption_service(&harness.router, &server).await;
    // After the settings, which carry the interval: the service's own is seconds, and a file
    // has to be seen twice.
    harness
        .hotfolders
        .set_poll_interval(Duration::from_millis(100));
    let folder = directory.path().join("inbox");
    std::fs::create_dir_all(&folder).expect("watched folder");
    let (status, body) = post_json(
        &harness.router,
        "/api/v1/hotfolders",
        serde_json::json!({
            "name": "inbox",
            "executor": { "kind": "daemon" },
            "path": folder.display().to_string(),
            "recursive": false,
            "category_id": null,
            "import_mode": "review",
            "processed_path": "processed",
            "failed_path": "failed",
            "enabled": true,
        }),
    )
    .await;
    assert!(status.is_success(), "{body}");

    for format in DROPPED {
        std::fs::write(
            folder.join(format!("release.{format}")),
            common::container_with_inner_addresses(format),
        )
        .expect("drop");
    }
    common::assert_links_follow_the_rule(&harness, &DROPPED, true).await;
    harness.hotfolders.shutdown().await;
}
