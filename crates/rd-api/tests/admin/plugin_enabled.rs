//! Switching an installed plugin off and back on.
//!
//! The flag lives in the settings document rather than in a table of its own, next to the
//! post-processing step list that already works that way. What matters here is the contract a
//! client sees: the state persists, it is idempotent, and a disabled plugin is still listed —
//! otherwise there would be no way to switch it back on.

use crate::common;

use axum::http::StatusCode;
use common::{get_json, patch_json, test_router};

const PLUGIN: &str = "019d0000-0000-7000-8000-000000000107";

#[tokio::test]
async fn a_plugin_can_be_switched_off_and_on_again() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;

    let (_, settings) = get_json(&router, "/api/v1/settings").await;
    assert_eq!(
        settings["disabled_plugins"].as_array().map(Vec::len),
        Some(0),
        "nothing is switched off to begin with"
    );

    let (status, body) = patch_json(
        &router,
        &format!("/api/v1/plugins/{PLUGIN}"),
        serde_json::json!({ "enabled": false }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (_, settings) = get_json(&router, "/api/v1/settings").await;
    assert_eq!(
        settings["disabled_plugins"],
        serde_json::json!([PLUGIN]),
        "the choice is persisted in the settings document"
    );

    let (status, _) = patch_json(
        &router,
        &format!("/api/v1/plugins/{PLUGIN}"),
        serde_json::json!({ "enabled": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, settings) = get_json(&router, "/api/v1/settings").await;
    assert_eq!(
        settings["disabled_plugins"],
        serde_json::json!([]),
        "switching it on again removes it rather than leaving a stale entry"
    );
}

#[tokio::test]
async fn switching_the_same_plugin_off_twice_records_it_once() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;

    for _ in 0..2 {
        let (status, body) = patch_json(
            &router,
            &format!("/api/v1/plugins/{PLUGIN}"),
            serde_json::json!({ "enabled": false }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    let (_, settings) = get_json(&router, "/api/v1/settings").await;
    assert_eq!(settings["disabled_plugins"], serde_json::json!([PLUGIN]));
}

const FIRST: &str = "019d0000-0000-7000-8000-000000165001";
const SECOND: &str = "019d0000-0000-7000-8000-000000165002";

/// A signed hoster package under the short name every one of these cases shares.
fn package(author: &rd_plugin_host::GeneratedKey, id: &str, name: &str) -> Vec<u8> {
    let manifest = format!(
        r#"manifest_version = 3
plugin_type = "resolver"
api_version = "0.12.0"
id = "{id}"
name = "{name}"
version = "1.0.0"
key_id = "short-name-fixture-v1"
public_key = "{public_key}"
max_concurrent_downloads = 1

[capabilities.net_http]
domains = ["short-name.test"]

[metadata]
description = "A hoster that shares its short name"
author = "Fixture Author"

[provider]
slug = "short_name"
kind = "hoster"
credentials = "api_key"
"#,
        public_key = author.public_base64,
    );
    rd_plugin_host::package_plugin(
        manifest.as_bytes(),
        b"\0asm\x0d\0\x01\0",
        &[],
        Some(&author.signing_key),
    )
    .expect("package")
}

/// RD-1650-12: a plugin whose short name another switched-on plugin has stays off, the answer
/// names both, and nothing of the settings is written. Once the other one is off, it goes on.
#[tokio::test]
async fn a_plugin_with_a_taken_short_name_is_not_switched_on() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let router = rd_api::router(harness.state.clone());
    let plugins = &harness.state.admin.plugins;
    let author = rd_plugin_host::generate_signing_key();
    plugins
        .verifier()
        .trust_key_base64("short-name-fixture-v1".to_owned(), &author.public_base64)
        .expect("trust the author");
    let switch = async |id: &str, enabled: bool| {
        patch_json(
            &router,
            &format!("/api/v1/plugins/{id}"),
            serde_json::json!({ "enabled": enabled }),
        )
        .await
    };
    plugins
        .install_bytes(package(&author, FIRST, "First"))
        .await
        .expect("install");
    assert_eq!(switch(FIRST, false).await.0, StatusCode::OK);
    plugins
        .install_bytes(package(&author, SECOND, "Second"))
        .await
        .expect("install");

    let (status, body) = switch(FIRST, true).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "plugin.short_name_taken", "{body}");
    assert_eq!(body["params"]["slug"], "short_name", "{body}");
    assert_eq!(body["params"]["name"], "Second", "{body}");
    let (_, settings) = get_json(&router, "/api/v1/settings").await;
    assert_eq!(settings["disabled_plugins"], serde_json::json!([FIRST]));

    // The one that is on is switched "on" again without a word.
    assert_eq!(switch(SECOND, true).await.0, StatusCode::OK);

    assert_eq!(switch(SECOND, false).await.0, StatusCode::OK);
    let (status, body) = switch(FIRST, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}
