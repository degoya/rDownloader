//! Download addresses (RD-1650-28): a caller without `api:queue` is told scheme, host and file
//! name; a session and a token with `api:queue` or `api:*` read the address as it is stored.

use std::sync::{Arc, Mutex};

use axum::{
    body::Body,
    http::{StatusCode, header},
};
use http_body_util::BodyExt;
use rd_core::{EventEnvelope, EventKind, PackageState, TorrentTracker, TrackerOrigin};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::{CONFIG_BEARER, INTAKE_BEARER, harness};
use crate::{
    archive_password_scope::{QUEUE_BEARER, reads_without},
    common::{
        self, API_BEARER, CAPTURE_BEARER, Harness, READ_BEARER, WAIT, eventually, get_with_bearer,
        post_with_bearer,
    },
    download_list::{package_of, paused_row},
};

/// Stands in every part of an address the short form leaves out.
pub(super) const PART: &str = "rd1650part";

const SHORT_NAMED: &str = "https://files.example.test/Movie.mkv";
/// The hoster's id gives way to the row's own name.
const SHORT_HOSTER: &str = "https://hoster.example.test/Episode.mkv";

fn named() -> String {
    format!("https://files.example.test/{PART}/Movie.mkv?part={PART}")
}

fn hoster() -> String {
    format!("https://hoster.example.test/file/{PART}")
}

/// A finished package with a file whose address names it, one whose address does not and one
/// torrent, and the ids of the package and of the file with two sources.
pub(super) struct Stored {
    pub(super) harness: Harness,
    package: String,
    download: String,
    pub(super) torrent: String,
}

pub(super) async fn stored(directory: &std::path::Path) -> Stored {
    let harness = harness(directory).await;
    let database = &harness.database;
    let first = package_of(&harness, directory, "Holiday", 1).await[0];
    let first = database.get_download(first).await.expect("read");
    let package = first.expect("the row").package_id;

    let mut row = paused_row(package, 1);
    row.source = named().parse().expect("url");
    row.file_name = "Movie.mkv".to_owned();
    let mirrors = [(named(), Some(1), None), (hoster(), Some(2), None)];
    let set = rd_core::SourceSet::checked(mirrors, None, &[], None).expect("set");
    let created = database.create_download_with_sources(row, set).await;
    let download = created.expect("download").id.to_string();

    let mut row = paused_row(package, 2);
    row.source = hoster().parse().expect("url");
    row.file_name = "Episode.mkv".to_owned();
    database.create_download(row).await.expect("download");

    let mut row = paused_row(package, 3);
    row.source = format!(
        "magnet:?xt=urn:btih:{}&dn=Swarm&tr=https%3A%2F%2Ft.test%2F{PART}",
        "ab".repeat(20)
    )
    .parse()
    .expect("url");
    row.file_name = "Swarm".to_owned();
    row.kind = rd_core::DownloadKind::Torrent;
    let torrent = database.create_download(row).await.expect("download").id;
    let metadata = rd_core::TorrentMetadataInfo {
        info_hash: "ab".repeat(20),
        name: "Swarm".to_owned(),
        total_bytes: rd_core::ByteCount::new(1).expect("bytes"),
        piece_length: 1,
        piece_count: 1,
        private: false,
        files: Vec::new(),
        trackers: vec![TorrentTracker::new(
            format!("https://tracker.example.test/{PART}/announce"),
            0,
            TrackerOrigin::User,
        )],
        web_seeds: vec![format!("https://seed.example.test/{PART}/")],
    };
    let state = rd_core::TorrentJobState {
        metadata: Some(metadata),
        ..Default::default()
    };
    database
        .set_download_torrent_state(torrent, state)
        .await
        .expect("torrent state");
    database
        .set_package_state(package, PackageState::Completed, None, None, None)
        .await
        .expect("finished");
    Stored {
        harness,
        package: package.to_string(),
        download,
        torrent: torrent.to_string(),
    }
}

/// `uri` as `bearer` reads it: the text of the body and the count it carries.
pub(super) async fn read(harness: &Harness, uri: &str, bearer: &str) -> (String, Option<String>) {
    let request = common::request_to("GET", uri)
        .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
        .body(Body::empty())
        .expect("request");
    let (status, headers, body) = common::send_raw(&harness.router, request).await;
    let body = String::from_utf8_lossy(&body).into_owned();
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    let total = headers.get("x-total-count");
    let total = total.map(|value| value.to_str().expect("text").to_owned());
    (body, total)
}

/// Every `GET` the policy table prices at `api:read`, so a route added tomorrow is asked too.
#[tokio::test]
async fn no_read_route_answers_more_of_an_address_than_its_short_form() {
    let directory = tempfile::tempdir().expect("tempdir");
    let stored = stored(directory.path()).await;
    let router = &stored.harness.router;
    for (id, shown) in [
        (&stored.download, "/api/v1/downloads/{id}/sources"),
        (&stored.torrent, "/api/v1/downloads/{id}/torrent"),
    ] {
        let answered = reads_without(router, &stored.package, id, "Movie", PART).await;
        for path in [
            "/api/v1/downloads",
            "/api/v1/downloads/{id}",
            "/api/v1/history",
            "/api/v1/history/export",
            shown,
        ] {
            assert!(answered.contains(&path), "{path} did not answer");
        }
    }
}

#[tokio::test]
async fn who_operates_the_queue_reads_the_whole_address() {
    let directory = tempfile::tempdir().expect("tempdir");
    let stored = stored(directory.path()).await;
    let harness = &stored.harness;
    let one = format!("/api/v1/downloads/{}", stored.download);
    let list = "/api/v1/downloads".to_owned();
    let page = "/api/v1/downloads?limit=9&offset=0".to_owned();
    let history = "/api/v1/history".to_owned();
    let sources = format!("{one}/sources");
    let table = "/api/v1/history/export".to_owned();
    let lines = "/api/v1/history/export?format=ndjson".to_owned();
    let bare = "https://hoster.example.test/";
    let trackers = format!("/api/v1/downloads/{}/torrent/trackers", stored.torrent);
    let session = common::sign_in(&harness.router, "a-sign-in-password").await;
    for (uri, shown) in [
        (list, vec![SHORT_NAMED, SHORT_HOSTER, "magnet:?dn=Swarm"]),
        (page, vec![SHORT_NAMED, SHORT_HOSTER, "magnet:?dn=Swarm"]),
        (one, vec![SHORT_NAMED]),
        (sources, vec![SHORT_NAMED, bare]),
        (history, vec![SHORT_NAMED, bare, "magnet:?dn=Swarm"]),
        (table, vec![SHORT_NAMED, bare, "magnet:?dn=Swarm"]),
        (lines, vec![SHORT_NAMED, bare, "magnet:?dn=Swarm"]),
        (trackers, vec!["https://tracker.example.test/"]),
    ] {
        for bearer in [READ_BEARER, INTAKE_BEARER, CONFIG_BEARER] {
            let (body, _) = read(harness, &uri, bearer).await;
            assert!(!body.contains(PART), "{bearer} {uri}: {body}");
            for address in &shown {
                assert!(body.contains(address), "{bearer} {uri} {address}: {body}");
            }
        }
        for bearer in [QUEUE_BEARER, API_BEARER] {
            let (body, _) = read(harness, &uri, bearer).await;
            assert!(body.contains(PART), "{bearer} {uri}: {body}");
        }
        if !uri.contains("/export") {
            let (status, body) = common::get_with_cookie(&harness.router, &uri, &session).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {body}");
            assert!(body.to_string().contains(PART), "session {uri}: {body}");
        }
    }
}

/// The history is the one search that reads addresses; it matches what the caller is answered.
#[tokio::test]
async fn a_search_reads_the_form_that_is_answered() {
    let directory = tempfile::tempdir().expect("tempdir");
    let stored = stored(directory.path()).await;
    let half = &PART[..PART.len() / 2];
    // The term, whether the short form holds it and whether the stored address does.
    let searches = [
        (PART.to_owned(), false, true),
        (PART.to_uppercase(), false, true),
        (half.to_owned(), false, true),
        (format!("files.example.test/{half}"), false, true),
        (format!("Movie.mkv?part={half}"), false, true),
        ("hoster.example.test/file".to_owned(), false, true),
        ("urn:btih".to_owned(), false, true),
        ("nowhere.example.test".to_owned(), false, false),
        ("hoster.example.test".to_owned(), true, true),
        ("MOVIE.mkv".to_owned(), true, true),
        ("files.example.test/Movie".to_owned(), true, false),
        ("Holiday".to_owned(), true, true),
    ];
    for (term, short, whole) in searches {
        let term = term
            .replace('/', "%2F")
            .replace('?', "%3F")
            .replace('=', "%3D");
        for (bearer, finds) in [
            (READ_BEARER, short),
            (INTAKE_BEARER, short),
            (CONFIG_BEARER, short),
            (QUEUE_BEARER, whole),
            (API_BEARER, whole),
        ] {
            for uri in ["history?limit=5", "history/export?format=ndjson"] {
                let uri = format!("/api/v1/{uri}&q={term}");
                let (body, total) = read(&stored.harness, &uri, bearer).await;
                let hits = body.matches("\"outcome\":").count();
                assert_eq!(hits, usize::from(finds), "{bearer} {uri}: {body}");
                let counted = Some(hits.to_string());
                assert_eq!(total, counted, "{bearer} {uri}: {body}");
            }
        }
    }
}

/// What the stream sends `bearer` for one event that quotes two addresses.
async fn heard(harness: &Harness, bearer: &str) -> String {
    let request = common::request_to("GET", "/api/v1/events")
        .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
        .body(Body::empty())
        .expect("request");
    let response = harness.router.clone().oneshot(request).await;
    let response = response.expect("response");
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
    harness.database.broadcast(EventEnvelope::new(
        EventKind::DownloadState,
        json!({
            "file_name": "Episode.mkv",
            "source": hoster(),
            "error": { "message": format!("GET {} failed", named()) },
        }),
    ));
    // The bus delivers in order: once this has arrived, the one before it has too.
    harness.database.broadcast(EventEnvelope::new(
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
    text()
}

#[tokio::test]
async fn the_event_stream_tells_a_reading_token_the_short_form() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = harness(directory.path()).await;
    let told = heard(&harness, READ_BEARER).await;
    assert!(!told.contains(PART), "{told}");
    assert!(told.contains(SHORT_HOSTER), "{told}");
    assert!(
        told.contains(&format!("GET {SHORT_NAMED} failed")),
        "{told}"
    );
    let whole = heard(&harness, QUEUE_BEARER).await;
    assert!(whole.contains(&hoster()), "{whole}");
    assert!(whole.contains(&named()), "{whole}");
}

/// The addresses an answer carries under `url`, at any depth.
fn urls(answer: &Value) -> Vec<&str> {
    match answer {
        Value::Array(items) => items.iter().flat_map(urls).collect(),
        Value::Object(map) => map
            .iter()
            .flat_map(|(key, value)| match value {
                Value::String(address) if key == "url" => vec![address.as_str()],
                nested => urls(nested),
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// An intake answers with the links it took: shortened for who may only add, whole for who may
/// operate the queue.
#[tokio::test]
async fn an_intake_answers_the_short_form() {
    let directory = tempfile::tempdir().expect("tempdir");
    let stored = stored(directory.path()).await;
    let router = &stored.harness.router;
    let (_, history) = get_with_bearer(router, "/api/v1/history", INTAKE_BEARER).await;
    let entry = history[0]["id"].as_i64().expect("an entry");
    let links = format!("{} {}", named(), hoster());
    let batch = json!({ "text": links, "source": "manual" });
    let captured = json!({ "text": links, "source": "browser_extension" });
    for (uri, bearer, body) in [
        ("/api/v1/collector/batches".to_owned(), INTAKE_BEARER, batch),
        (
            "/api/v1/capture/batches".to_owned(),
            CAPTURE_BEARER,
            captured,
        ),
        (
            format!("/api/v1/history/{entry}/readd"),
            INTAKE_BEARER,
            json!({}),
        ),
    ] {
        let (status, answer) = post_with_bearer(router, &uri, bearer, body.clone()).await;
        assert_eq!(status, StatusCode::CREATED, "{uri}: {answer}");
        let told = urls(&answer);
        assert!(told.contains(&SHORT_NAMED), "{uri}: {answer}");
        assert!(
            told.iter().all(|url| !url.contains(PART)),
            "{uri}: {answer}"
        );
        if bearer == INTAKE_BEARER {
            let (status, answer) = post_with_bearer(router, &uri, API_BEARER, body).await;
            assert_eq!(status, StatusCode::CREATED, "{uri}: {answer}");
            assert!(
                urls(&answer).iter().any(|url| url.contains(PART)),
                "{answer}"
            );
        }
    }
    let uri = "/api/v1/downloads";
    let body = json!({ "url": named(), "paused": true });
    for (bearer, source) in [
        (INTAKE_BEARER, SHORT_NAMED.to_owned()),
        (API_BEARER, named()),
    ] {
        let (status, added) = post_with_bearer(router, uri, bearer, body.clone()).await;
        assert_eq!(status, StatusCode::CREATED, "{added}");
        assert_eq!(added["source"], source, "{bearer}: {added}");
    }
}
