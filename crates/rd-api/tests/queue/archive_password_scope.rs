//! Who reads an archive password (RD-1640-03): the read scope sees that a package has one, the
//! queue scope and a signed-in session see the value.
//!
//! The routes are not listed here. Every `GET` the policy table prices at `api:read` is asked, so
//! a route added tomorrow is covered with its entry in the table.

use crate::{common, download_list::package_of};

use std::sync::{Arc, Mutex};

use axum::{
    body::Body,
    http::{StatusCode, header},
};
use common::{API_BEARER, Harness, Options, READ_BEARER, WAIT, eventually};
use http_body_util::BodyExt;
use rd_core::{EventEnvelope, EventKind, PackageState};
use serde_json::{Value, json};
use tower::ServiceExt;

const PASSWORD: &str = "rd1640-archive-password-marker";
pub(crate) const QUEUE_BEARER: &str = "test-queue-bearer-token";
const INTAKE_BEARER: &str = "test-intake-bearer-token";
const CONFIG_BEARER: &str = "test-config-bearer-token";

/// A finished package of one file with an archive password, and the ids of both.
struct Stored {
    harness: Harness,
    package: String,
    download: String,
}

async fn stored(directory: &std::path::Path) -> Stored {
    let options = Options::default()
        .login()
        .parked()
        .token(QUEUE_BEARER, "api:queue")
        .token(INTAKE_BEARER, "api:intake")
        .token(CONFIG_BEARER, "api:config");
    let harness = common::harness(directory, options).await;
    let download = package_of(&harness, directory, "Scoped", 1).await[0];
    let package = harness
        .database
        .get_download(download)
        .await
        .expect("read")
        .expect("the row")
        .package_id
        .to_string();
    Stored {
        harness,
        package,
        download: download.to_string(),
    }
}

impl Stored {
    /// Sets the password the way the interface does, and finishes the package so that the
    /// history has a row of it.
    async fn protect(&self) {
        let uri = format!("/api/v1/packages/{}", self.package);
        let body = json!({ "password": PASSWORD });
        let (status, answer) =
            common::patch_with_bearer(&self.harness.router, &uri, QUEUE_BEARER, body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        self.harness
            .database
            .set_package_state(
                self.package.parse().expect("package id"),
                PackageState::Completed,
                None,
                None,
                None,
            )
            .await
            .expect("finished");
    }

    async fn get(&self, uri: &str, bearer: &str) -> (StatusCode, String) {
        let request = common::request_to("GET", uri)
            .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
            .body(Body::empty())
            .expect("request");
        let (status, _, body) = common::send_text(&self.harness.router, request).await;
        (status, body)
    }

    /// The package as `uri` answers it: the row itself, or the one row of a list.
    async fn row(&self, uri: &str, bearer: &str) -> Value {
        let (status, body) = self.get(uri, bearer).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        let answer: Value = serde_json::from_str(&body).expect("json");
        match answer {
            Value::Array(mut rows) => {
                assert_eq!(rows.len(), 1, "{uri}");
                rows.remove(0)
            }
            row => row,
        }
    }

    /// The three reads that answer a package: the list, one page of it and the single row.
    fn package_reads(&self) -> [String; 3] {
        [
            "/api/v1/packages".to_owned(),
            "/api/v1/packages?limit=5&offset=0".to_owned(),
            format!("/api/v1/packages/{}", self.package),
        ]
    }
}

#[tokio::test]
async fn the_read_scope_sees_that_a_password_is_set_and_not_the_password() {
    let directory = tempfile::tempdir().expect("tempdir");
    let stored = stored(directory.path()).await;
    stored.protect().await;
    // The intake and configuration scopes reach these routes only because they include reading.
    for bearer in [READ_BEARER, INTAKE_BEARER, CONFIG_BEARER] {
        for uri in stored.package_reads() {
            let row = stored.row(&uri, bearer).await;
            assert_eq!(row["has_password"], true, "{bearer} {uri}: {row}");
            assert!(row.get("password").is_none(), "{bearer} {uri}: {row}");
        }
    }
}

#[tokio::test]
async fn the_queue_scope_and_a_session_still_read_the_password() {
    let directory = tempfile::tempdir().expect("tempdir");
    let stored = stored(directory.path()).await;
    stored.protect().await;
    let session = common::sign_in(&stored.harness.router, "a-sign-in-password").await;
    for uri in stored.package_reads() {
        for bearer in [QUEUE_BEARER, API_BEARER] {
            let row = stored.row(&uri, bearer).await;
            assert_eq!(row["password"], PASSWORD, "{bearer} {uri}: {row}");
            assert_eq!(row["has_password"], true, "{bearer} {uri}: {row}");
        }
        let (status, answer) =
            common::get_with_cookie(&stored.harness.router, &uri, &session).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let row = answer.get(0).unwrap_or(&answer);
        assert_eq!(row["password"], PASSWORD, "session {uri}: {row}");
    }
}

/// Asks every `GET` a reading token may call with one; `secret` must be in no answer. Returns the
/// paths that answered. The event stream never ends and has its own test below.
pub(crate) async fn reads_without(
    router: &axum::Router,
    package: &str,
    download: &str,
    search: &str,
    secret: &str,
) -> Vec<&'static str> {
    let mut answered = Vec::new();
    for (path, method, required) in rd_api::policy_rows() {
        if method != "GET" || required != Some("api:read") || path == "/api/v1/events" {
            continue;
        }
        let id = if path.starts_with("/api/v1/packages/") {
            package
        } else {
            download
        };
        let mut uri = path.replace("{id}", id).replace("{locale}", "en");
        if path == "/api/v1/queue/search" {
            uri.push_str(&format!("?q={search}"));
        }
        assert!(!uri.contains('{'), "{path}: a parameter this test fills in");
        let request = common::request_to("GET", &uri)
            .header(header::AUTHORIZATION, format!("Bearer {READ_BEARER}"))
            .body(Body::empty())
            .expect("request");
        let (status, _, body) = common::send_text(router, request).await;
        assert_ne!(status, StatusCode::UNAUTHORIZED, "{uri}: {body}");
        assert_ne!(status, StatusCode::FORBIDDEN, "{uri}: {body}");
        assert!(!body.contains(secret), "{uri} answers with it: {body}");
        if status.is_success() {
            answered.push(path);
        }
    }
    answered
}

#[tokio::test]
async fn no_read_route_answers_with_an_archive_password() {
    let directory = tempfile::tempdir().expect("tempdir");
    let stored = stored(directory.path()).await;
    stored.protect().await;
    let answered = reads_without(
        &stored.harness.router,
        &stored.package,
        &stored.download,
        "Scoped",
        PASSWORD,
    )
    .await;
    // The routes that show the package or what came of it have to have shown something.
    for path in [
        "/api/v1/downloads",
        "/api/v1/downloads/{id}",
        "/api/v1/history",
        "/api/v1/history/export",
        "/api/v1/packages",
        "/api/v1/packages/{id}",
        "/api/v1/packages/{id}/postprocess",
        "/api/v1/postprocess/queue",
        "/api/v1/queue/search",
    ] {
        assert!(answered.contains(&path), "{path} did not answer");
    }
}

/// The name `stem` with [`PASSWORD`] as its marker.
fn marked(stem: &str) -> String {
    format!("{stem}{{{{{PASSWORD}}}}}.rar")
}

/// Puts a marker where it has to stay as it is: into the address of `stored`'s download, its file
/// on disk and the file tree of its torrent.
async fn stored_with_markers(directory: &std::path::Path) -> Stored {
    let mut stored = stored(directory).await;
    let database = &stored.harness.database;
    let package = stored.package.parse().expect("package id");
    let mut row = crate::download_list::paused_row(package, 1);
    row.source = format!("https://files.example.test/{}", marked("Address"))
        .parse()
        .expect("url");
    row.file_name = marked("Disk");
    row.kind = rd_core::DownloadKind::Torrent;
    let row = database.create_download(row).await.expect("download");
    let metadata = rd_core::TorrentMetadataInfo {
        info_hash: "00".repeat(20),
        name: marked("Torrent"),
        total_bytes: rd_core::ByteCount::new(1).expect("bytes"),
        piece_length: 1,
        piece_count: 1,
        private: false,
        files: vec![rd_core::TorrentFileEntry {
            index: 0,
            path: vec!["Folder".to_owned(), marked("Tree")],
            length: rd_core::ByteCount::new(1).expect("bytes"),
        }],
        trackers: Vec::new(),
        web_seeds: Vec::new(),
    };
    let state = rd_core::TorrentJobState {
        metadata: Some(metadata),
        ..Default::default()
    };
    database
        .set_download_torrent_state(row.id, state)
        .await
        .expect("torrent state");
    stored.download = row.id.to_string();
    stored
}

/// An NZB whose one file is announced under a marked name, queued.
async fn queue_marked_nzb(stored: &Stored, directory: &std::path::Path) {
    let database = &stored.harness.database;
    let import = rd_db::NewNzbImport {
        name: "Release".to_owned(),
        sha256: "ab".repeat(32),
        category_id: None,
        source: rd_core::IngressSource::Manual,
        priority: None,
        import_mode: rd_core::ImportMode::Review,
        source_path: None,
        password: None,
        announce_arrival: false,
        files: vec![rd_db::NewNzbFile {
            subject: marked("Usenet"),
            poster: "poster".to_owned(),
            groups: vec!["alt.binaries.test".to_owned()],
            segments: vec![rd_db::NewNzbSegment {
                number: 1,
                bytes: 128,
                message_id: "payload@example.test".to_owned(),
            }],
        }],
    };
    let import = database.add_nzb_import(import).await.expect("import");
    let folder = directory.join("usenet");
    let priority = rd_core::DownloadPriority::Normal;
    let queued = database.enqueue_nzb_import(import.id, folder, priority, true);
    queued.await.expect("queued");
}

/// A name that has to match the address, the swarm or the disk stays as it is stored. The read
/// scope is answered it without the password; who reads passwords is answered the whole name.
#[tokio::test]
async fn a_name_that_stays_as_it_is_reads_without_its_password() {
    let directory = tempfile::tempdir().expect("tempdir");
    let stored = stored_with_markers(directory.path()).await;
    queue_marked_nzb(&stored, directory.path()).await;
    stored.protect().await;

    let (router, download) = (&stored.harness.router, &stored.download);
    let answered = reads_without(router, &stored.package, download, "Disk", PASSWORD).await;
    let one = format!("/api/v1/downloads/{download}");
    let reads = [
        ("/api/v1/downloads", "/api/v1/downloads".to_owned()),
        ("/api/v1/downloads/{id}", one.clone()),
        ("/api/v1/downloads/{id}/torrent", format!("{one}/torrent")),
        ("/api/v1/history", "/api/v1/history".to_owned()),
        (
            "/api/v1/history/export",
            "/api/v1/history/export".to_owned(),
        ),
        (
            "/api/v1/history/export",
            "/api/v1/history/export?format=ndjson".to_owned(),
        ),
    ];
    for (path, uri) in reads {
        assert!(answered.contains(&path), "{path} did not answer");
        for bearer in [READ_BEARER, INTAKE_BEARER, CONFIG_BEARER] {
            let (status, body) = stored.get(&uri, bearer).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {body}");
            assert!(!body.contains(PASSWORD), "{bearer} {uri}: {body}");
            assert!(body.contains("[redacted]"), "{bearer} {uri}: {body}");
        }
        for bearer in [QUEUE_BEARER, API_BEARER] {
            let (status, body) = stored.get(&uri, bearer).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {body}");
            assert!(!body.contains("[redacted]"), "{bearer} {uri}: {body}");
            assert!(body.contains(PASSWORD), "{bearer} {uri}: {body}");
        }
    }
    // A search does not look into such a name for who is answered it masked.
    assert!(answered.contains(&"/api/v1/queue/search"), "no search");
    for (bearer, finds) in [(READ_BEARER, false), (QUEUE_BEARER, true)] {
        let (status, body) = stored.get("/api/v1/queue/search?q=Disk", bearer).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body.contains("Disk"), finds, "{bearer}: {body}");
    }
    let (_, list) = stored.get("/api/v1/downloads", READ_BEARER).await;
    for name in ["Address", "Disk", "Usenet"] {
        assert!(list.contains(name), "{name}: {list}");
    }
}

/// A text search reads a marked name only for who reads passwords: for everybody else it matches
/// nothing in it, and the counts say the same. A clean name beside a marked address is found.
#[tokio::test]
async fn a_search_does_not_reach_into_a_marked_name() {
    let directory = tempfile::tempdir().expect("tempdir");
    let stored = stored_with_markers(directory.path()).await;
    stored.protect().await;
    let rows = |uri: String, bearer: &'static str| {
        let router = &stored.harness.router;
        async move {
            let request = common::request_to("GET", &uri)
                .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                .body(Body::empty())
                .expect("request");
            let (status, headers, body) = common::send_raw(router, request).await;
            let body = String::from_utf8_lossy(&body);
            assert_eq!(status, StatusCode::OK, "{uri}: {body}");
            let total = headers.get("x-total-count");
            let total = total.map(|value| value.to_str().expect("text").to_owned());
            let hits = body.matches("\"id\":").count();
            (total, hits)
        }
    };
    let part = &PASSWORD[..PASSWORD.len() / 2];
    let searches = [
        (part.to_owned(), false),
        (part.to_uppercase(), false),
        (format!("%7B%7B{part}"), false),
        (format!("%257B%257B{part}"), false),
        ("Scoped".to_owned(), true),
        (String::new(), true),
    ];
    for (bearer, whole) in [
        (READ_BEARER, false),
        (INTAKE_BEARER, false),
        (CONFIG_BEARER, false),
        (QUEUE_BEARER, true),
        (API_BEARER, true),
    ] {
        for (term, clean) in &searches {
            let expected = usize::from(whole || *clean);
            for uri in ["history?limit=5", "history/export?format=ndjson"] {
                // The disk's name is no part of the history; the address is stored encoded.
                let expected = if term.starts_with("%7B") { 0 } else { expected };
                let found = rows(format!("/api/v1/{uri}&q={term}"), bearer).await;
                let counted = Some(expected.to_string());
                assert_eq!(found, (counted, expected), "{bearer} {uri} {term:?}");
            }
        }
        let uri = format!("/api/v1/queue/search?q={part}");
        let (_, found) = rows(uri, bearer).await;
        assert_eq!(found, usize::from(whole), "{bearer}");
    }
}

#[tokio::test]
async fn the_event_stream_of_a_reading_token_never_carries_the_password() {
    let directory = tempfile::tempdir().expect("tempdir");
    let stored = stored(directory.path()).await;
    let request = common::request_to("GET", "/api/v1/events")
        .header(header::AUTHORIZATION, format!("Bearer {READ_BEARER}"))
        .body(Body::empty())
        .expect("request");
    let response = stored
        .harness
        .router
        .clone()
        .oneshot(request)
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let heard: Arc<Mutex<Vec<u8>>> = Arc::default();
    let sink = Arc::clone(&heard);
    let mut body = response.into_body();
    let listener = tokio::spawn(async move {
        while let Some(Ok(frame)) = body.frame().await {
            if let Some(data) = frame.data_ref() {
                sink.lock().expect("stream").extend_from_slice(data);
            }
        }
    });

    stored.protect().await;
    // An event that quotes a name as it is stored.
    stored.harness.database.broadcast(EventEnvelope::new(
        EventKind::DownloadState,
        json!({ "files": [{ "file_name": marked("Quoted") }] }),
    ));
    // The bus delivers in order: once this has arrived, everything before it has too.
    stored.harness.database.broadcast(EventEnvelope::new(
        EventKind::QueueState,
        json!({ "state": "finished" }),
    ));
    let text = || String::from_utf8_lossy(&heard.lock().expect("stream")).into_owned();
    eventually(WAIT, "the closing event on the stream", || {
        let arrived = text().contains("queue.state");
        async move { arrived.then_some(()) }
    })
    .await;
    listener.abort();
    let heard = text();
    assert!(heard.contains("package.state"), "{heard}");
    assert!(heard.contains("Quoted{{[redacted]}}.rar"), "{heard}");
    assert!(!heard.contains(PASSWORD), "{heard}");
}

/// The adapters for other programs show the queue in those programs' own words, which have a
/// place for a password in one case; it stays empty whatever the key may do.
#[tokio::test]
async fn the_compatibility_adapters_never_answer_with_the_password() {
    let directory = tempfile::tempdir().expect("tempdir");
    let stored = stored(directory.path()).await;
    stored.protect().await;
    let (database, key) = (&stored.harness.database, rd_db::SERVICE_SETTINGS_KEY);
    // A null document indexed mutably becomes an object holding the one switch.
    let mut settings = database
        .get_setting(key)
        .await
        .expect("read")
        .unwrap_or_default();
    settings["aria2_rpc_enabled"] = true.into();
    database
        .set_setting(key.to_owned(), settings)
        .await
        .expect("the aria2 adapter on");

    let mut requests = Vec::new();
    for mode in ["queue", "history"] {
        let uri = format!("/sabnzbd/api?mode={mode}&apikey={API_BEARER}&output=json");
        requests.push((
            uri.clone(),
            common::request_to("GET", &uri).body(Body::empty()),
        ));
    }
    let uri = "/api/v2/torrents/info".to_owned();
    let request = common::request_to("GET", &uri)
        .header(header::COOKIE, format!("SID={API_BEARER}"))
        .body(Body::empty());
    requests.push((uri, request));
    for method in ["aria2.tellWaiting", "aria2.tellStopped"] {
        let call = json!({
            "jsonrpc": "2.0", "method": method, "id": 1,
            "params": [format!("token:{API_BEARER}"), 0, 100],
        });
        let request = common::request_to("POST", "/jsonrpc")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(call.to_string()));
        requests.push((method.to_owned(), request));
    }
    for (name, request) in requests {
        let (status, _, body) =
            common::send_text(&stored.harness.router, request.expect("request")).await;
        assert_eq!(status, StatusCode::OK, "{name}: {body}");
        assert!(!body.contains(PASSWORD), "{name}: {body}");
    }
}
