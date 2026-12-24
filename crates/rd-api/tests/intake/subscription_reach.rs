//! RD-1660-04: whether a subscription's entries may point into the own network, over REST.
//!
//! Every address here is answered by one local listener that stands in for the global proxy, so
//! nothing leaves the machine: it records what was asked for, whether as a tunnel to a checked
//! address or as a plain proxy request, and answers with a small file, with a redirect into the
//! home network, or with a feed. The poll that queues by itself is held for every kind by
//! `rd-api-core`'s `subscription_service/address_tests.rs`.

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::http::StatusCode;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use crate::common::{self, eventually, get_json, post_json, put_json};

/// The code an entry carries that may not go into the own network.
const REFUSED: &str = "collector.check_internal_address";

/// A public address: documentation space, reached only through the listener.
const PUBLIC: &str = "203.0.113.9";

/// `host/path` of everything that was asked for.
type Asked = Arc<Mutex<BTreeSet<String>>>;

fn was_asked(asked: &Asked, address: &str) -> bool {
    rd_testkit::lock(asked).contains(address)
}

/// One request's target and its `Host` header; `None` when the client went away.
async fn head(stream: &mut TcpStream) -> Option<(String, String)> {
    let mut raw = Vec::new();
    let mut buffer = [0_u8; 4096];
    while !raw.windows(4).any(|window| window == b"\r\n\r\n") {
        match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => return None,
            Ok(read) => raw.extend_from_slice(&buffer[..read]),
        }
    }
    let text = String::from_utf8_lossy(&raw).into_owned();
    let target = text.split_whitespace().nth(1)?.to_owned();
    let host = text
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("host")
                .then(|| value.trim().to_owned())
        })
        .unwrap_or_default();
    text.starts_with("CONNECT ")
        .then(|| ("CONNECT".to_owned(), host.clone()))
        .or(Some((target, host)))
}

/// The listener: a proxy that answers everything itself. A path under `/moved/` is redirected to
/// the same name in the home network, `/feed.xml` lists `entries`.
async fn proxy(entries: &[&str]) -> (u16, Asked) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let asked = Asked::default();
    let log = Arc::clone(&asked);
    let feed = feed(entries);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let (log, feed) = (Arc::clone(&log), feed.clone());
            tokio::spawn(async move {
                let Some((mut target, mut host)) = head(&mut stream).await else {
                    return;
                };
                if target == "CONNECT" {
                    let opened = b"HTTP/1.1 200 Connection established\r\n\r\n";
                    if stream.write_all(opened).await.is_err() {
                        return;
                    }
                    let Some(inner) = head(&mut stream).await else {
                        return;
                    };
                    (target, host) = inner;
                }
                let path = match target.strip_prefix("http://") {
                    Some(absolute) => absolute.split_once('/').map_or("", |(_, path)| path),
                    None => target.trim_start_matches('/'),
                };
                rd_testkit::lock(&log).insert(format!("{host}/{path}"));
                let _ = stream.write_all(answer(path, &feed).as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    (port, asked)
}

fn answer(path: &str, feed: &str) -> String {
    if let Some(name) = path.strip_prefix("moved/") {
        return format!(
            "HTTP/1.1 302 Found\r\nlocation: http://192.168.1.10/behind/{name}\r\n\
             content-length: 0\r\nconnection: close\r\n\r\n"
        );
    }
    let (kind, body) = if path == "feed.xml" {
        ("application/rss+xml", feed)
    } else {
        ("application/octet-stream", "file")
    };
    format!(
        "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n{body}",
        body.len()
    )
}

fn feed(entries: &[&str]) -> String {
    let items: String = entries
        .iter()
        .map(|entry| {
            format!(
                "<item><title>{entry}</title><guid>{entry}</guid>\
                 <pubDate>Wed, 04 Feb 2026 13:00:00 GMT</pubDate>\
                 <enclosure url=\"{entry}\" length=\"4\" type=\"application/octet-stream\"/></item>"
            )
        })
        .collect();
    format!(
        "<?xml version=\"1.0\"?><rss version=\"2.0\"><channel><title>Releases</title>{items}\
         </channel></rss>"
    )
}

/// A service whose global proxy is the listener.
async fn behind_the_proxy(directory: &std::path::Path, port: u16) -> common::Harness {
    let harness = common::test_harness(directory).await;
    let profile = harness
        .database
        .create_proxy_profile(rd_db::NewProxyProfile {
            name: "global".to_owned(),
            kind: rd_core::ProxyKind::Http,
            endpoint: format!("http://127.0.0.1:{port}")
                .parse()
                .expect("endpoint"),
            username: None,
            secret_ref: None,
            resolves_names: false,
        })
        .await
        .expect("proxy profile");
    harness
        .scheduler
        .update_runtime_settings(rd_scheduler::RuntimeSettings {
            global_proxy_profile_id: Some(profile.id),
            ..rd_scheduler::RuntimeSettings::default()
        })
        .await
        .expect("global proxy");
    harness
}

/// A feed subscription, switched off so that only the test polls it.
fn definition(url: &str) -> Value {
    json!({
        "name": "Releases",
        "url": url,
        "kind": "feed",
        "enabled": false,
        "mode": "review",
        "interval_seconds": 3_600
    })
}

async fn created(router: &axum::Router, definition: Value) -> Value {
    let (status, created) = post_json(router, "/api/v1/subscriptions", definition).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    created
}

fn id(subscription: &Value) -> String {
    subscription["id"].as_str().expect("id").to_owned()
}

/// Archives one entry per address, each waiting for review.
async fn entries(
    harness: &common::Harness,
    subscription: &Value,
    addresses: &[String],
) -> Vec<rd_core::SubscriptionItem> {
    harness
        .database
        .record_subscription_items(
            id(subscription).parse().expect("subscription id"),
            addresses
                .iter()
                .map(|address| crate::address_rule::entry(address, address))
                .collect(),
        )
        .await
        .expect("items")
}

/// The ways a person hands an archived entry on.
const WAYS: [&str; 3] = ["review", "bulk-review", "requeue"];

async fn hand_on(
    router: &axum::Router,
    subscription: &Value,
    way: &str,
    items: &[&rd_core::SubscriptionItem],
) {
    let subscription = id(subscription);
    let ids: Vec<String> = items.iter().map(|item| item.id.to_string()).collect();
    match way {
        "review" => {
            for id in ids {
                let uri = format!("/api/v1/subscriptions/items/{id}");
                let (status, body) = put_json(router, &uri, json!({ "state": "queued" })).await;
                assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
            }
        }
        "bulk-review" => {
            let uri = format!("/api/v1/subscriptions/{subscription}/items/pending");
            let body = json!({ "state": "queued", "item_ids": ids });
            let (status, body) = put_json(router, &uri, body).await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
        _ => {
            let uri = format!("/api/v1/subscriptions/{subscription}/items/requeue");
            let (status, body) = post_json(router, &uri, json!({ "item_ids": ids })).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["refused"], json!([]), "{body}");
        }
    }
}

/// The candidate under `address` once its online check has settled.
async fn checked(database: &rd_db::Database, address: &str) -> rd_core::LinkCandidate {
    let address: url::Url = address.parse().expect("url");
    eventually(Duration::from_secs(30), "the entry was checked", || {
        let address = address.clone();
        async move {
            database
                .list_candidates()
                .await
                .ok()?
                .into_iter()
                .find(|candidate| {
                    candidate.url == address
                        && candidate.checked_at.is_some()
                        && candidate.state != rd_core::LinkCandidateState::Checking
                })
        }
    })
    .await
}

/// The entries that lead into the own network: a home address, this machine, a name that
/// resolves to it, and a public address that redirects home. With each what is asked for once it
/// is allowed.
fn inward(way: &str) -> [(String, String); 4] {
    [
        (
            format!("http://192.168.1.10/{way}.bin"),
            format!("192.168.1.10/{way}.bin"),
        ),
        (
            format!("http://127.0.0.1/{way}.bin"),
            format!("127.0.0.1/{way}.bin"),
        ),
        (
            format!("http://localhost/{way}.bin"),
            format!("localhost/{way}.bin"),
        ),
        (
            format!("http://{PUBLIC}/moved/{way}.bin"),
            format!("192.168.1.10/behind/{way}.bin"),
        ),
    ]
}

/// A new subscription to a public address holds its entries to the internet, however they are
/// handed on: the refused ones stay in the LinkGrabber with the reason, a public one and a magnet
/// go on.
#[tokio::test]
async fn a_new_public_subscription_keeps_its_entries_on_the_internet() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (port, asked) = proxy(&[]).await;
    let harness = behind_the_proxy(directory.path(), port).await;
    let subscription = created(
        &harness.router,
        definition(&format!("http://{PUBLIC}/feed.xml")),
    )
    .await;
    for (number, way) in WAYS.into_iter().enumerate() {
        let inward = inward(way);
        let public = format!("http://{PUBLIC}/{way}.bin");
        let magnet = format!("magnet:?xt=urn:btih:{number:040x}&dn={way}");
        let mut addresses: Vec<String> =
            inward.iter().map(|(address, _)| address.clone()).collect();
        addresses.extend([public.clone(), magnet.clone()]);
        let items = entries(&harness, &subscription, &addresses).await;
        let items: Vec<_> = items.iter().collect();
        hand_on(&harness.router, &subscription, way, &items).await;

        for (address, reached) in &inward {
            let candidate = checked(&harness.database, address).await;
            assert_eq!(
                candidate.error_code.as_deref(),
                Some(REFUSED),
                "{way}: {candidate:?}"
            );
            assert!(!was_asked(&asked, reached), "{way}: {reached}");
        }
        for address in [&public, &magnet] {
            let candidate = checked(&harness.database, address).await;
            assert_eq!(
                candidate.state,
                rd_core::LinkCandidateState::Online,
                "{way}: {candidate:?}"
            );
        }
        assert!(was_asked(&asked, &format!("{PUBLIC}/{way}.bin")), "{way}");
    }
}

/// Allowed, each of the same entries is asked for as a pasted link is.
#[tokio::test]
async fn an_allowed_subscription_reaches_into_the_own_network() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (port, asked) = proxy(&[]).await;
    let harness = behind_the_proxy(directory.path(), port).await;
    let mut definition = definition(&format!("http://{PUBLIC}/feed.xml"));
    definition["allow_local_network"] = json!(true);
    let subscription = created(&harness.router, definition).await;
    assert_eq!(
        subscription["allow_local_network"], true,
        "a value that is sent wins: {subscription}"
    );
    for way in WAYS {
        let inward = inward(way);
        let addresses: Vec<String> = inward.iter().map(|(address, _)| address.clone()).collect();
        let items = entries(&harness, &subscription, &addresses).await;
        let items: Vec<_> = items.iter().collect();
        hand_on(&harness.router, &subscription, way, &items).await;
        for (address, reached) in &inward {
            let candidate = checked(&harness.database, address).await;
            assert_eq!(candidate.error_code, None, "{way}: {candidate:?}");
            assert!(was_asked(&asked, reached), "{way}: {reached}");
        }
    }
}

/// Polls a subscription that queues by itself and reads a feed naming a home address first and a
/// public one after it.
async fn queued_by_itself(allowed: bool) {
    const HOME: &str = "http://192.168.1.10/inside.bin";
    let directory = tempfile::tempdir().expect("tempdir");
    let public = format!("http://{PUBLIC}/outside.bin");
    let (port, asked) = proxy(&[HOME, &public]).await;
    let harness = behind_the_proxy(directory.path(), port).await;
    // The listener answers for the feed as well, asked directly or as the proxy.
    let mut definition = definition(&format!("http://127.0.0.1:{port}/feed.xml"));
    definition["mode"] = json!("auto_queue");
    definition["backlog"] = json!({ "mode": "since", "since": "2026-01-01T00:00:00Z" });
    definition["allow_local_network"] = json!(allowed);
    let subscription = created(&harness.router, definition).await;
    let uri = format!("/api/v1/subscriptions/{}/poll", id(&subscription));
    let (status, _) = post_json(&harness.router, &uri, json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED);

    let mut wanted = vec![public.clone()];
    if allowed {
        wanted.push(HOME.to_owned());
        wanted.sort();
    }
    let database = &harness.database;
    let queue = || async move {
        let downloads = database.list_downloads().await.expect("downloads");
        let mut sources: Vec<String> = downloads
            .into_iter()
            .map(|download| download.source.to_string())
            .collect();
        sources.sort();
        sources
    };
    eventually(
        Duration::from_secs(30),
        "the public entry is queued",
        || {
            let (sources, wanted) = (queue(), &wanted);
            async move {
                let sources = sources.await;
                wanted
                    .iter()
                    .all(|entry| sources.contains(entry))
                    .then_some(())
            }
        },
    )
    .await;
    assert_eq!(queue().await, wanted);
    assert_eq!(was_asked(&asked, "192.168.1.10/inside.bin"), allowed);
    if !allowed {
        // Refused, and still where a person finds it, with the reason.
        let left = checked(database, HOME).await;
        assert_eq!(left.error_code.as_deref(), Some(REFUSED), "{left:?}");
        assert_ne!(left.state, rd_core::LinkCandidateState::Enqueued);
        assert!(left.package_id.is_some(), "{left:?}");
    }
}

#[tokio::test]
async fn a_poll_leaves_a_refused_entry_in_the_linkgrabber() {
    queued_by_itself(false).await;
}

#[tokio::test]
async fn an_allowed_poll_queues_an_entry_in_the_home_network() {
    queued_by_itself(true).await;
}

/// Without the field the server decides by the subscription's own address; a value that is sent
/// wins either way.
#[tokio::test]
async fn a_new_subscription_is_allowed_by_where_its_own_address_is() {
    let directory = tempfile::tempdir().expect("tempdir");
    let scripts = directory.path().join("scripts");
    std::fs::create_dir_all(&scripts).expect("scripts");
    std::fs::write(scripts.join("links.sh"), "echo https://example.test/a\n").expect("script");
    let router = common::test_router(directory.path()).await;
    let gitlab = json!({ "forge": "gitlab" });
    for (kind, url, allowed) in [
        ("feed", "http://192.168.1.10/feed.xml", true),
        ("feed", "http://[fd00:6600::10]/feed.xml", true),
        ("indexer", "http://127.0.0.1:9117/api", true),
        ("site_rule", "http://localhost:8080/list", true),
        ("git_release", "https://10.0.0.5/team/tool", true),
        ("script", "script:links.sh", true),
        ("feed", "http://203.0.113.9/feed.xml", false),
        ("media", "https://203.0.113.9/channel", false),
        ("gallery", "https://203.0.113.9/gallery", false),
        ("indexer", "https://203.0.113.9/api", false),
        ("git_release", "https://203.0.113.9/team/tool", false),
        // Reserved, but neither the home network nor this machine.
        ("feed", "http://198.18.0.9/feed.xml", false),
    ] {
        let mut definition = definition(url);
        definition["kind"] = json!(kind);
        if kind == "git_release" {
            definition["git_release"] = gitlab.clone();
        }
        let decided = created(&router, definition.clone()).await;
        assert_eq!(decided["allow_local_network"], allowed, "{kind} {url}");
        definition["allow_local_network"] = json!(!allowed);
        let sent = created(&router, definition).await;
        assert_eq!(sent["allow_local_network"], !allowed, "{kind} {url}");
    }
}

/// An edit without the field keeps the stored value, also when the address moves.
#[tokio::test]
async fn an_edit_changes_the_permission_only_when_it_says_so() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = common::test_router(directory.path()).await;
    let subscription = created(&router, definition("http://203.0.113.9/feed.xml")).await;
    let uri = format!("/api/v1/subscriptions/{}", id(&subscription));
    for (url, sent, stored) in [
        ("http://203.0.113.9/other.xml", None, false),
        ("http://192.168.1.10/feed.xml", None, false),
        ("http://192.168.1.10/feed.xml", Some(true), true),
        ("http://203.0.113.9/feed.xml", None, true),
        ("http://203.0.113.9/feed.xml", Some(false), false),
    ] {
        let mut definition = definition(url);
        if let Some(sent) = sent {
            definition["allow_local_network"] = json!(sent);
        }
        let (status, updated) = put_json(&router, &uri, definition).await;
        assert_eq!(status, StatusCode::OK, "{updated}");
        assert_eq!(updated["allow_local_network"], stored, "{url} {sent:?}");
        let (_, listed) = get_json(&router, "/api/v1/subscriptions").await;
        assert_eq!(listed[0]["allow_local_network"], stored, "{listed}");
    }
}
