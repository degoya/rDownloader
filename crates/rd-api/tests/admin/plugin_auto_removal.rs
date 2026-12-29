//! The service removes replaced plugin versions by itself (RD-1750-04).
//!
//! What these hold: the last replaced version stays until the running one has answered a real
//! call, older ones go at once; what runs, what unfinished work is bound to, what the next start
//! loads, what is under test, a version put aside by a rollback and one installed since the start
//! never go; the switch stops it and is the administrator's; and what goes is recorded as the
//! service's own act. The look is called directly: when it runs is the loop's business.

use crate::common;

use axum::http::StatusCode;
use common::{Harness, delete_json, parked_harness, post_json};
use serde_json::json;

const PLUGIN: &str = "019d0000-0000-7000-8000-0000001750a4";

fn install(directory: &std::path::Path, versions: &[&str]) {
    for version in versions {
        let path = directory.join("plugins").join(PLUGIN).join(version);
        std::fs::create_dir_all(&path).expect("version directory");
        std::fs::write(
            path.join("manifest.toml"),
            format!(
                r#"manifest_version = 3
plugin_type = "resolver"
api_version = "0.12.0"
id = "{PLUGIN}"
name = "Replaced"
version = "{version}"
key_id = "fixture-v1"
public_key = "5C0fhOCoSaW9Ucdh1x3lUw05IX8YfNzJcgXkgnwjzeY="
max_concurrent_downloads = 1

[capabilities.net_http]
domains = ["example.test"]

[metadata]
description = "A replaced-versions fixture"
author = "Fixture Author"

[provider]
slug = "auto_removal"
kind = "hoster"
credentials = "api_key"
"#
            ),
        )
        .expect("manifest");
        std::fs::write(path.join("component.wasm"), b"\0asm\x0d\0\x01\0").expect("component");
    }
}

/// The versions on disk, in name order.
fn on_disk(directory: &std::path::Path) -> Vec<String> {
    let mut versions: Vec<String> = std::fs::read_dir(directory.join("plugins").join(PLUGIN))
        .expect("plugin directory")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    versions.sort();
    versions
}

/// A service that started with `versions` installed.
async fn started_with(directory: &std::path::Path, versions: &[&str]) -> Harness {
    let harness = parked_harness(directory).await;
    install(directory, versions);
    record_start(&harness).await;
    harness
}

/// What a start does before it loads a plugin: the stored choices, then what is installed.
async fn record_start(harness: &Harness) {
    let plugins = &harness.state.admin.plugins;
    let choices = harness
        .database
        .list_plugin_version_choices()
        .await
        .expect("choices")
        .into_iter()
        .map(|row| {
            (
                row.plugin_id,
                rd_plugin_host::VersionChoice {
                    active: row.active_version,
                    staged: row.staged_version,
                },
            )
        })
        .collect();
    plugins.set_version_choices(choices);
    plugins
        .record_started_versions()
        .await
        .expect("the start records what it loads");
}

/// Files one finished call, as the plugin host does.
async fn called(harness: &Harness, version: &str, operation: &str, outcome: &str) {
    harness
        .database
        .record_plugin_execution(rd_db::NewPluginExecution {
            plugin_id: PLUGIN.to_owned(),
            plugin_version: version.to_owned(),
            plugin_type: "resolver".to_owned(),
            operation: operation.to_owned(),
            correlation_id: format!("{version}-{operation}-{outcome}"),
            outcome: outcome.to_owned(),
            error_class: None,
            message: None,
            started_at: rd_core::Timestamp::now(),
            duration_ms: 1,
        })
        .await
        .expect("execution");
}

/// One look, and the versions it says it removed, in name order.
async fn look(harness: &Harness) -> Vec<String> {
    let mut removed: Vec<String> = rd_api::plugin_auto_removal::look(&harness.state)
        .await
        .unwrap_or_else(|error| panic!("the look failed: {}", error.message()))
        .into_iter()
        .map(|entry| entry.version)
        .collect();
    removed.sort();
    removed
}

async fn removals(harness: &Harness) -> Vec<rd_db::AuditRecord> {
    harness
        .database
        .query_audit_records(&rd_db::AuditQuery {
            action: Some(rd_core::AuditAction::PluginRemoved),
            limit: 50,
            ..rd_db::AuditQuery::default()
        })
        .await
        .expect("audit")
}

async fn choose(harness: &Harness, action: &str, version: &str) {
    let (status, body) = post_json(
        &harness.router,
        &format!("/api/v1/plugins/{PLUGIN}/lifecycle/{action}"),
        json!({ "version": version }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{action} {version}: {body}");
}

/// The owner's rule: the version replaced last waits for the new one's first good call. Being
/// loaded, a refused call, a mere question and another version's success do not count.
#[tokio::test]
async fn the_last_replaced_version_stays_until_the_running_one_worked() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = started_with(directory.path(), &["1.0.0", "2.0.0", "3.0.0"]).await;

    assert_eq!(look(&harness).await, ["1.0.0"], "older than the last one");
    assert_eq!(on_disk(directory.path()), ["2.0.0", "3.0.0"]);

    called(&harness, "2.0.0", "resolve", "ok").await;
    called(&harness, "3.0.0", "resolve", "failed").await;
    called(&harness, "3.0.0", "claims_url", "ok").await;
    assert!(look(&harness).await.is_empty());
    assert_eq!(on_disk(directory.path()), ["2.0.0", "3.0.0"]);
    assert_eq!(removals(&harness).await.len(), 1, "no record of nothing");

    called(&harness, "3.0.0", "resolve", "ok").await;
    // The proof is stored: a restart in between does not lose it.
    record_start(&harness).await;
    assert_eq!(look(&harness).await, ["2.0.0"]);
    assert_eq!(on_disk(directory.path()), ["3.0.0"]);

    let records = removals(&harness).await;
    assert_eq!(records.len(), 2, "one record per removed version");
    for record in &records {
        assert_eq!(record.actor_kind, rd_core::AuditActorKind::System);
        assert_eq!(record.via, rd_core::AuditChannel::Internal);
        assert_eq!(
            record.details.get("source").map(String::as_str),
            Some("superseded_automatic")
        );
    }
    assert!(look(&harness).await.is_empty(), "nothing is left to do");
    assert_eq!(removals(&harness).await.len(), 2);
}

/// The recorded predecessor stays as well where it is not the newest of the older ones.
#[tokio::test]
async fn the_version_a_rollback_returns_to_stays_until_the_running_one_worked() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = started_with(directory.path(), &["1.0.0", "2.0.0", "3.0.0", "4.0.0"]).await;
    choose(&harness, "activate", "1.0.0").await;
    choose(&harness, "activate", "4.0.0").await;
    record_start(&harness).await;

    assert_eq!(look(&harness).await, ["2.0.0"]);
    assert_eq!(on_disk(directory.path()), ["1.0.0", "3.0.0", "4.0.0"]);

    let (status, body) = post_json(
        &harness.router,
        &format!("/api/v1/plugins/{PLUGIN}/lifecycle/rollback"),
        json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the rollback has its target: {body}"
    );
}

#[tokio::test]
async fn a_version_unfinished_downloads_need_stays() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = started_with(directory.path(), &["1.0.0", "2.0.0", "3.0.0"]).await;
    crate::plugin_versions::pinned_download_of(&harness.database, PLUGIN, "1.0.0").await;
    called(&harness, "3.0.0", "resolve", "ok").await;

    assert_eq!(look(&harness).await, ["2.0.0"]);
    assert_eq!(on_disk(directory.path()), ["1.0.0", "3.0.0"]);
}

/// Chosen for the next start, or under test: an older version somebody wants stays, although
/// the running one has worked.
#[tokio::test]
async fn a_chosen_version_stays() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = started_with(directory.path(), &["1.0.0", "2.0.0", "3.0.0"]).await;
    called(&harness, "3.0.0", "resolve", "ok").await;
    choose(&harness, "stage", "1.0.0").await;
    choose(&harness, "activate", "2.0.0").await;

    assert!(look(&harness).await.is_empty());
    assert_eq!(on_disk(directory.path()), ["1.0.0", "2.0.0", "3.0.0"]);
}

/// Rolled back from 2.0.0: it is not a leftover, and an automatic update would fetch it again
/// and make it active. Only the removal by hand takes it.
#[tokio::test]
async fn a_newer_version_put_aside_stays() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = started_with(directory.path(), &["1.0.0", "2.0.0"]).await;
    choose(&harness, "activate", "1.0.0").await;
    record_start(&harness).await;
    called(&harness, "1.0.0", "resolve", "ok").await;

    assert!(look(&harness).await.is_empty());
    assert_eq!(on_disk(directory.path()), ["1.0.0", "2.0.0"]);

    let (status, body) = delete_json(&harness.router, "/api/v1/plugins/superseded").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(on_disk(directory.path()), ["1.0.0"], "{body}");
}

/// Installed since the start, an older version waits for somebody to choose it, also when the
/// same version was removed before.
#[tokio::test]
async fn a_version_installed_since_the_start_stays() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = started_with(directory.path(), &["1.0.0", "3.0.0"]).await;
    called(&harness, "3.0.0", "resolve", "ok").await;
    assert_eq!(look(&harness).await, ["1.0.0"]);

    install(directory.path(), &["1.0.0", "2.0.0"]);
    assert!(look(&harness).await.is_empty());
    assert_eq!(on_disk(directory.path()), ["1.0.0", "2.0.0", "3.0.0"]);
}

/// Off, nothing goes; the switch is on in a document that never named it.
#[tokio::test]
async fn the_switch_stops_it() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = started_with(directory.path(), &["1.0.0", "2.0.0", "3.0.0"]).await;
    called(&harness, "3.0.0", "resolve", "ok").await;

    crate::restart::set(&harness, json!({ "plugin_superseded_auto_remove": false })).await;
    assert!(look(&harness).await.is_empty());
    assert_eq!(on_disk(directory.path()), ["1.0.0", "2.0.0", "3.0.0"]);
    assert!(removals(&harness).await.is_empty());

    crate::restart::set(&harness, json!({ "plugin_superseded_auto_remove": true })).await;
    assert_eq!(look(&harness).await, ["1.0.0", "2.0.0"]);
}
