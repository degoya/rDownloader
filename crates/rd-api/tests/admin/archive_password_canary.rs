//! An archive password stays out of the log and of the diagnostics bundle (RD-1640-03).
//!
//! Apart from the canary suite (`canaries`), because an archive password is the one stored value
//! the API does hand back (`tests/queue/archive_password_scope.rs`): what is searched here is
//! only what a person passes on for support. A value of its own goes in each way a password
//! arrives: typed into a package, typed into a package's name, pasted with links, in the name of an
//! NZB that is uploaded and in the name of one that a watched folder refuses. The first is then tried on an archive it
//! does not open, so the unpacker and its error path run with it in reach.

use crate::{canaries, common};

use std::{io::Write, path::Path, sync::Arc, time::Duration};

use axum::{Router, body::Body, http::header};
use canaries::support::{Scan, contains, data_directory, drain, expect_ok, rest};
use rd_core::DownloadState;
use rd_diagnostics::capture::{CaptureStats, LogCaptureLayer};
use serde_json::{Value, json};
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, registry};

const PACKAGE: &str = "rd1640-package-password";
const GRABBER: &str = "rd1640-grabber-password";
const UPLOADED: &str = "rd1640-uploaded-password";
const NAMED: &str = "rd1640-named-password";
const WATCHED: &str = "rd1640-watched-password";

const NZB: &str = r#"<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">
  <file poster="tester" subject="release.bin">
    <groups><group>alt.binaries.test</group></groups>
    <segments><segment bytes="42" number="1">release@example</segment></segments>
  </file>
</nzb>"#;

/// A finished package whose archive the stored password does not open, unpacked on request.
async fn unpack_with_the_wrong_password(harness: &common::Harness, scan: &mut Scan) {
    let router = &harness.router;
    let request = json!({ "url": "https://files.example.test/Protected.zip", "paused": true });
    let created = expect_ok(router, scan, "POST", "/api/v1/downloads", request).await;
    let id = created["id"]
        .as_str()
        .expect("id")
        .parse()
        .expect("download id");
    let uri = format!(
        "/api/v1/packages/{}",
        created["package_id"].as_str().expect("package")
    );
    // A password in the name as well; the one given beside it is the package's.
    let change = json!({ "password": PACKAGE, "name": format!("Protected{{{{{NAMED}}}}}") });
    let package = expect_ok(router, scan, "PATCH", &uri, change).await;

    let folder = Path::new(package["destination"].as_str().expect("folder"));
    std::fs::create_dir_all(folder).expect("folder");
    let file = std::fs::File::create(folder.join("Protected.zip")).expect("archive");
    let mut archive = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .with_aes_encryption(zip::AesMode::Aes256, "another password");
    archive.start_file("inside.txt", options).expect("member");
    archive.write_all(b"content").expect("content");
    archive.finish().expect("archive written");

    for state in [
        DownloadState::Queued,
        DownloadState::Resolving,
        DownloadState::Downloading,
        DownloadState::Verifying,
        DownloadState::Completed,
    ] {
        harness
            .database
            .transition_download(id, state)
            .await
            .expect("transition");
    }
    let extract = format!("{uri}/extract");
    expect_ok(router, scan, "POST", &extract, json!({})).await;
    let steps = format!("{uri}/postprocess");
    common::eventually(Duration::from_secs(30), "the failed unpack step", || {
        let steps = &steps;
        async move {
            let (_, bytes) = rest(router, "GET", steps, None).await;
            let rows: Value = serde_json::from_slice(&bytes).unwrap_or_default();
            rows.as_array()?
                .iter()
                .any(|step| step["state"] == "failed")
                .then_some(())
        }
    })
    .await;
}

/// Uploads an NZB whose name carries its password, as the interface does.
async fn upload_named(router: &Router, file_name: &str) {
    let (content_type, body) = common::multipart(file_name, "application/x-nzb", NZB.as_bytes());
    let request = common::request_to("POST", "/api/v1/nzb/imports")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", common::API_BEARER),
        )
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .expect("request");
    let (status, answer) = common::send(router, request).await;
    assert!(status.is_success(), "{answer}");
    assert_eq!(answer["has_password"], true, "{answer}");
}

/// Drops a file a watched folder cannot import, and waits until it has moved it away.
async fn drop_into_watched_folder(harness: &common::Harness, folder: &Path, scan: &mut Scan) {
    std::fs::create_dir_all(folder).expect("watched folder");
    // The service's own interval is seconds; the file has to be seen twice.
    harness
        .hotfolders
        .set_poll_interval(Duration::from_millis(100));
    let request = json!({
        "name": "inbox",
        "executor": { "kind": "daemon" },
        "path": folder.display().to_string(),
        "recursive": false,
        "category_id": null,
        "import_mode": "review",
        "processed_path": "processed",
        "failed_path": "failed",
        "enabled": true,
    });
    expect_ok(&harness.router, scan, "POST", "/api/v1/hotfolders", request).await;
    let name = format!("Broken{{{{{WATCHED}}}}}.nzb");
    std::fs::write(folder.join(&name), "not an NZB").expect("drop");
    let moved = folder.join("failed").join(&name);
    common::eventually(
        Duration::from_secs(30),
        "the refused file moved away",
        || {
            let there = moved.exists();
            async move { there.then_some(()) }
        },
    )
    .await;
}

#[tokio::test]
async fn an_archive_password_is_neither_in_the_log_nor_in_the_diagnostics_bundle() {
    data_directory();
    let (layer, mut stream) = LogCaptureLayer::with_stats(Arc::new(CaptureStats::default()));
    // Thread-local, and the test's runtime is this one thread; see the canary suite.
    let _capture = tracing::subscriber::set_default(
        registry()
            .with(EnvFilter::new(canaries::LOG_FILTER))
            .with(layer),
    );
    tracing::warn!(target: "rd_canaries", code = "canaries.witness", "the capture listens");
    let directory = tempfile::tempdir().expect("tempdir");
    let options = common::Options::default().login().parked();
    let harness = common::harness(directory.path(), options).await;
    let router = &harness.router;
    let mut lines = Vec::new();
    // The answers of these requests may carry the password; nothing below searches them.
    let mut answers = Scan::default();

    unpack_with_the_wrong_password(&harness, &mut answers).await;
    drain(&mut stream, &harness.database, &mut lines).await;
    let pasted = json!({
        "text": "https://files.example.test/Pasted.part1.rar",
        "source": "api",
        "source_label": null,
        "package_name": "Pasted",
        "password": GRABBER,
    });
    let batches = "/api/v1/collector/batches";
    expect_ok(router, &mut answers, "POST", batches, pasted).await;
    upload_named(router, &format!("Release{{{{{UPLOADED}}}}}.nzb")).await;
    drop_into_watched_folder(&harness, &directory.path().join("inbox"), &mut answers).await;
    harness.hotfolders.shutdown().await;

    drain(&mut stream, &harness.database, &mut lines).await;
    let mut handed_out = Scan::default();
    canaries::bundle(router, &mut handed_out).await;
    for uri in [
        "/api/v1/diagnostics/logs?limit=500",
        "/api/v1/diagnostics/logs/export",
        "/api/v1/audit/records?limit=500",
        "/api/v1/audit/export",
    ] {
        let (status, bytes) = rest(router, "GET", uri, None).await;
        assert!(status.is_success(), "{uri}: {status}");
        handed_out.record(format!("GET {uri}"), bytes);
    }
    drain(&mut stream, &harness.database, &mut lines).await;
    handed_out.record("log capture", lines);

    // Every search has to have had something to search: the capture listened, and the watched
    // folder said what it did with the file.
    for witness in ["canaries.witness", "hotfolder import failed"] {
        assert!(handed_out.shows("log capture", witness), "{witness}");
    }
    let entries = handed_out
        .0
        .iter()
        .filter(|(place, _)| place.starts_with("diagnostics bundle "));
    assert!(
        entries.count() >= 5,
        "the bundle has fewer entries than its preview"
    );

    let mut found = Vec::new();
    for (place, bytes) in &handed_out.0 {
        for password in [PACKAGE, NAMED, GRABBER, UPLOADED, WATCHED] {
            if contains(bytes, password.as_bytes()) {
                found.push(format!("{password} in {place}"));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}
