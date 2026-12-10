//! Plugins built on first use file their invocations too (RD-1560-42).
//!
//! The notification destinations and the remote-job plugins are not built at the start but the
//! first time their service asks for them, from a registry of their own -- which recorded
//! nothing, so `GET /api/v1/plugins/{id}/executions` stayed empty for them however often they
//! crashed. Each test installs a bundled plugin with fuel for one instruction, has the service
//! that loads it on first use call it, and reads the row the trap left through that route. They
//! drive real components and are named `on_real_components`, so the `no-components` profile
//! leaves them out.

use crate::common;

use axum::http::StatusCode;
use common::{get_json, post_json, test_harness};
use serde_json::{Value, json};

/// The development key the test harness trusts, as `intake/nzb_remote_job.rs` installs with.
const DEV_PUBLIC_KEY: &str = "5C0fhOCoSaW9Ucdh1x3lUw05IX8YfNzJcgXkgnwjzeY=";

/// A bundled plugin with its built component, unsigned, under the development key, and fuel
/// for one instruction: whatever the component does first runs out of it.
fn starved_package(directory: &str) -> Vec<u8> {
    let crate_root =
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR at run time");
    let root = std::path::Path::new(&crate_root)
        .join("../../plugins")
        .join(directory);
    let manifest = rd_plugin_host::artifact::bundled_manifest(directory)
        .lines()
        .map(|line| {
            if line.starts_with("key_id = ") {
                "key_id = \"dev\"".to_owned()
            } else if line.starts_with("public_key = ") {
                format!("public_key = \"{DEV_PUBLIC_KEY}\"")
            } else if line.starts_with("fuel = ") {
                "fuel = 1".to_owned()
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        manifest.contains("\nfuel = 1"),
        "{directory} declares no fuel"
    );
    let mut locales: Vec<(String, Vec<u8>)> = std::fs::read_dir(root.join("locales"))
        .expect("the plugin's locales")
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let language = name.strip_suffix(".json")?.to_owned();
            Some((language, std::fs::read(entry.path()).ok()?))
        })
        .collect();
    locales.sort_by(|left, right| left.0.cmp(&right.0));
    rd_plugin_host::package_plugin(
        manifest.as_bytes(),
        &rd_plugin_host::artifact::component(&format!("rd-plugin-{directory}")),
        &locales,
        None,
    )
    .expect("package")
}

/// Installs the starved plugin and answers its id. Installed straight into the store, as an
/// installation the service found at its start: nothing builds it until a service asks.
async fn install_starved(harness: &common::Harness, directory: &str) -> String {
    harness
        .state
        .admin
        .plugins
        .install_bytes(starved_package(directory))
        .await
        .expect("install")
        .manifest
        .id
        .to_string()
}

/// The one entry the plugin's history holds, once the log's write -- off the caller's path by
/// design -- has landed.
async fn the_entry(harness: &common::Harness, plugin_id: &str) -> Value {
    let uri = format!("/api/v1/plugins/{plugin_id}/executions");
    for _ in 0..100 {
        let (status, entries) = get_json(&harness.router, &uri).await;
        assert_eq!(status, StatusCode::OK, "{entries}");
        let entries = entries.as_array().expect("a list").clone();
        if let [entry] = entries.as_slice() {
            return entry.clone();
        }
        assert!(entries.is_empty(), "one call, one entry: {entries:?}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("no execution was recorded for {plugin_id}");
}

#[tokio::test]
async fn a_notification_destination_loaded_on_first_use_records_its_fuel_trap_on_real_components() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    let plugin_id = install_starved(&harness, "ntfy-notifier").await;

    // Saving the target is the notification hub's first question about its plugins: the
    // destinations are built here, from the installer, and only checked by the host.
    let (status, target) = post_json(
        &harness.router,
        "/api/v1/notifications/targets",
        json!({
            "name": "Starved ntfy",
            "kind": "plugin",
            "endpoint": "rdownloader-history-test",
            "config": { "plugin_id": plugin_id },
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{target}");
    let id = target["id"].as_str().expect("id");

    let (status, result) = post_json(
        &harness.router,
        &format!("/api/v1/notifications/targets/{id}/test"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(
        result["ok"], false,
        "one instruction delivers nothing: {result}"
    );

    let entry = the_entry(&harness, &plugin_id).await;
    assert_eq!(entry["plugin_type"], "notifier", "{entry}");
    assert_eq!(entry["operation"], "deliver", "{entry}");
    assert_eq!(entry["outcome"], "fuel", "{entry}");
    assert_eq!(entry["error_class"], "plugin.fuel_exhausted", "{entry}");
}

#[tokio::test]
async fn a_remote_job_plugin_loaded_on_first_use_records_its_fuel_trap_on_real_components() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    let plugin_id = install_starved(&harness, "torbox-jobs").await;
    let account = harness
        .database
        .create_account(rd_db::NewAccount {
            provider: "torbox".to_owned(),
            label: "torbox account".to_owned(),
            username: None,
            credential_mode: None,
            secret_ref: None,
            cookie_ref: None,
            proxy_profile_id: None,
            enabled: true,
        })
        .await
        .expect("account")
        .id;

    // The first job is the remote-job service's first question about its plugins: the runners
    // are built here, and the plugin is asked whether it takes the magnet.
    let hash: String = std::iter::repeat_n('a', 40).collect();
    let (status, answer) = post_json(
        &harness.router,
        &format!("/api/v1/accounts/{account}/remote-jobs"),
        json!({ "magnet": format!("magnet:?xt=urn:btih:{hash}&dn=Starved") }),
    )
    .await;
    // A plugin out of fuel takes no job.
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{answer}");
    assert_eq!(answer["code"], "plugin.remote_job_failed", "{answer}");

    let entry = the_entry(&harness, &plugin_id).await;
    assert_eq!(entry["plugin_type"], "remote-job", "{entry}");
    assert_eq!(entry["operation"], "claims", "{entry}");
    assert_eq!(entry["outcome"], "fuel", "{entry}");
    assert_eq!(entry["error_class"], "plugin.fuel_exhausted", "{entry}");
}
