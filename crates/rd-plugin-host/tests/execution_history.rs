//! Every plugin type files its invocations in the execution history (RD-1560-12).
//!
//! `GET /plugins/{id}/executions` used to stay empty for every plugin but the resolvers: the
//! extension types and the transfer backends ran without the log. Each test here gives a real
//! component of one type a fuel budget of one instruction, calls it, and reads the row the
//! trap left in `plugin_executions`.

use std::sync::Arc;

use rd_plugin_host::{
    ExecutionLog, PluginManifest, TransferBackend, TransferState, TransferTarget,
    artifact::component, extension::FolderCrawler,
};
use tokio_util::sync::CancellationToken;

/// A bundled plugin's manifest, with fuel for one instruction: whatever the component does
/// first runs out of it.
fn starved(plugin: &str) -> PluginManifest {
    let path = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("dir"))
        .join("../../plugins")
        .join(plugin)
        .join("manifest.toml");
    let text = std::fs::read_to_string(path).expect("manifest");
    // As packaged: a source may leave its domains to the packager (RD-1560-39).
    let text = rd_plugin_host::complete_manifest(&text, None, None).expect("complete");
    let mut manifest: PluginManifest = toml::from_str(&text).expect("parse manifest");
    manifest.limits.fuel = 1;
    manifest
}

async fn database() -> (rd_db::Database, tempfile::TempDir) {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_db::Database::open(directory.path().join("db.sqlite"))
        .await
        .expect("database");
    (database, directory)
}

/// The one row `plugin_id` has, once the log's write -- off the caller's path by design --
/// has landed.
async fn the_row(database: &rd_db::Database, plugin_id: &str) -> rd_db::PluginExecution {
    for _ in 0..100 {
        let mut stored = database
            .plugin_executions(plugin_id, 10)
            .await
            .expect("history");
        if !stored.is_empty() {
            assert_eq!(stored.len(), 1, "{stored:?}");
            return stored.remove(0);
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("no execution was recorded for {plugin_id}");
}

#[tokio::test]
async fn a_crawler_that_runs_out_of_fuel_leaves_a_row() {
    let (database, _directory) = database().await;
    let manifest = starved("box-crawler");
    let plugin_id = manifest.id.to_string();
    let crawler = FolderCrawler::new(manifest, &component("rd-plugin-box-crawler"), None)
        .expect("compile")
        .with_execution_log(ExecutionLog::new(database.clone()));

    crawler
        .claims("https://app.box.com/s/abc123")
        .await
        .expect_err("one instruction is not enough");

    let row = the_row(&database, &plugin_id).await;
    assert_eq!(row.plugin_type, "crawler");
    assert_eq!(row.operation, "claims_url");
    assert_eq!(row.outcome, "fuel");
    assert_eq!(row.error_class.as_deref(), Some("plugin.fuel_exhausted"));
}

#[tokio::test]
async fn a_transfer_backend_that_runs_out_of_fuel_leaves_a_row() {
    let (database, _directory) = database().await;
    let manifest = starved("example-transfer");
    let plugin_id = manifest.id.to_string();
    let backend = TransferBackend::new(manifest, &component("rd-plugin-example-transfer"))
        .expect("compile")
        .with_execution_log(ExecutionLog::new(database.clone()));
    let part_directory = tempfile::tempdir().expect("tempdir");
    let part = rd_files::PartFile::open(part_directory.path().join("download.part"), None)
        .await
        .expect("part file");
    let state = TransferState::new(
        TransferTarget {
            part,
            committed: 0,
            total: None,
        },
        CancellationToken::new(),
        rd_limits::ScopedLimiter::unlimited(),
        backend.manifest().capabilities.net_stream.clone(),
        Arc::new(rd_http::tls_client_config(&[]).expect("tls")),
        Arc::new(|_, _| {}),
    );

    backend
        .probe(state, "example+tcp://127.0.0.1:9/file".to_owned(), None)
        .await
        .expect_err("one instruction is not enough");

    let row = the_row(&database, &plugin_id).await;
    assert_eq!(row.plugin_type, "transfer");
    assert_eq!(row.operation, "probe");
    assert_eq!(row.outcome, "fuel");
    assert_eq!(row.error_class.as_deref(), Some("plugin.fuel_exhausted"));
}
