//! RD-1560-15: the tools answer what their routes answer, and read a page where the route does.
//!
//! `list_configuration` rebuilt five of its six sections next to the route, and the provider
//! table came out with `device_flow: false` whatever was installed; `enqueue_collector` rebuilt
//! the route's loop and turned every total failure into one generic code. Both now ask the
//! route's code, which these tests hold by comparing the two answers.

use crate::common::{get_with_bearer, post_with_bearer};

use super::{API_BEARER, NOBODY, handshake, installation_parts, ok, refused_with};

/// Every section of `list_configuration` is its route's answer, value for value.
#[tokio::test]
async fn every_configuration_section_is_its_route_s_answer() {
    let directory = tempfile::tempdir().expect("tempdir");
    // The installation carries an account and a proxy profile, so those two are not empty.
    let (router, _database) = installation_parts(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;
    for &(section, path) in rd_api_mcp::CONFIG_SECTION_ROUTES {
        let (status, route) = get_with_bearer(&router, path, API_BEARER).await;
        assert!(status.is_success(), "{path}: {status} {route}");
        let tool = ok(
            &router,
            &session,
            "list_configuration",
            serde_json::json!({ "section": section }),
        )
        .await;
        assert_eq!(tool, route, "section {section} differs from {path}");
    }
}

/// A call that enqueues nothing fails with the code the route fails with, not a generic one.
#[tokio::test]
async fn a_total_enqueue_failure_carries_the_route_s_code() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, _database) = installation_parts(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;
    let (status, route) = post_with_bearer(
        &router,
        "/api/v1/collector/packages/enqueue",
        API_BEARER,
        serde_json::json!({ "ids": [NOBODY] }),
    )
    .await;
    assert!(status.is_client_error(), "{status} {route}");
    let route_code = route["code"].as_str().expect("the route's code");
    let tool_code = refused_with(
        &router,
        &session,
        "enqueue_collector",
        serde_json::json!({ "package_ids": [NOBODY] }),
    )
    .await;
    assert_eq!(tool_code, route_code);
    assert_ne!(tool_code, "collector.enqueue_failed");
}

/// `list_packages` with `limit=10` answers the page the route's page reader cuts: ten rows, the
/// same ten in the same order, with the whole list's count beside them.
#[tokio::test]
async fn list_packages_answers_the_route_s_page() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, database) = installation_parts(directory.path()).await;
    for number in 0..25 {
        let name = format!("Package.{number:02}");
        database
            .create_package(rd_db::NewPackage {
                id: rd_core::PackageId::new(),
                destination: directory.path().join(&name).to_string_lossy().into_owned(),
                name,
                category_id: None,
                priority: Some(rd_core::DownloadPriority::Normal),
                postprocess_level: None,
                script: None,
                enrichment: Vec::new(),
            })
            .await
            .expect("package");
    }
    let session = handshake(&router, API_BEARER).await;
    let page = ok(
        &router,
        &session,
        "list_packages",
        serde_json::json!({ "limit": 10, "offset": 5 }),
    )
    .await;
    let items = page["items"].as_array().expect("items");
    assert_eq!(items.len(), 10, "{page}");
    assert_eq!(page["total"], 25, "{page}");
    assert_eq!(page["truncated"], true, "{page}");
    let (status, route) =
        get_with_bearer(&router, "/api/v1/packages?limit=10&offset=5", API_BEARER).await;
    assert!(status.is_success(), "{status} {route}");
    let ids = |rows: &[serde_json::Value]| -> Vec<String> {
        rows.iter()
            .map(|row| row["id"].as_str().unwrap_or_default().to_owned())
            .collect()
    };
    assert_eq!(ids(items), ids(route.as_array().expect("route page")));
}

/// A disabled automation is listed with its definition and its own (empty) run history, now
/// that every definition and every run comes from one read each instead of one per automation.
#[tokio::test]
async fn a_disabled_automation_is_listed_with_its_definition_and_runs() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, _database) = installation_parts(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;
    let vocabulary = ok(
        &router,
        &session,
        "get_automation_vocabulary",
        serde_json::json!({}),
    )
    .await;
    let trigger = vocabulary["triggers"][0].clone();
    for (name, enabled) in [("On", true), ("Off", false)] {
        ok(
            &router,
            &session,
            "create_automation",
            serde_json::json!({ "definition": {
                "name": name, "enabled": enabled, "trigger": trigger,
                "condition": { "type": "always" }, "actions": [{ "kind": "pause_package" }]
            }}),
        )
        .await;
    }
    let listed = ok(
        &router,
        &session,
        "list_automations",
        serde_json::json!({ "with_runs": true }),
    )
    .await;
    let rows = listed.as_array().expect("automations");
    assert_eq!(rows.len(), 2, "{listed}");
    for row in rows {
        assert!(row["definition"]["id"].is_string(), "{row}");
        assert_eq!(row["runs"], serde_json::json!([]), "{row}");
    }
}

/// `check_links` and `list_collector` read the links they name and no others: a second batch's
/// links stay out of the first one's check, and each listed package carries its own links.
#[tokio::test]
async fn link_reads_keep_to_their_own_links() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, _database) = installation_parts(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;
    let mut batches = Vec::new();
    for (name, text) in [
        (
            "First",
            "https://files.example.invalid/a.bin\nhttps://files.example.invalid/b.bin",
        ),
        ("Second", "https://other.example.invalid/c.bin"),
    ] {
        let collected = ok(
            &router,
            &session,
            "collect_links",
            serde_json::json!({ "text": text, "package_name": name }),
        )
        .await;
        batches.push(collected["batch_id"].as_str().expect("batch id").to_owned());
    }
    let checked = ok(
        &router,
        &session,
        "check_links",
        serde_json::json!({ "batch_id": batches[0], "wait_seconds": 1 }),
    )
    .await;
    let candidates = checked["candidates"].as_array().expect("candidates");
    assert_eq!(candidates.len(), 2, "{checked}");
    assert!(
        candidates.iter().all(|candidate| candidate["url"]
            .as_str()
            .is_some_and(|url| url.starts_with("https://files.example.invalid/"))),
        "{checked}"
    );
    let one = candidates[0]["id"].clone();
    let checked = ok(
        &router,
        &session,
        "check_links",
        serde_json::json!({ "candidate_ids": [one], "wait_seconds": 1 }),
    )
    .await;
    assert_eq!(
        checked["candidates"].as_array().map(Vec::len),
        Some(1),
        "{checked}"
    );
    assert_eq!(checked["candidates"][0]["id"], one, "{checked}");

    let listed = ok(
        &router,
        &session,
        "list_collector",
        serde_json::json!({ "limit": 1 }),
    )
    .await;
    assert_eq!(listed["total"], 2, "{listed}");
    assert_eq!(listed["truncated"], true, "{listed}");
    let page = listed["items"].as_array().expect("items");
    assert_eq!(page.len(), 1, "{listed}");
    let package = &page[0];
    let links = package["candidates"].as_array().expect("links");
    assert!(!links.is_empty(), "{listed}");
    assert!(
        links.iter().all(|link| link["package_id"] == package["id"]),
        "a package listed another package's links: {listed}"
    );
}
