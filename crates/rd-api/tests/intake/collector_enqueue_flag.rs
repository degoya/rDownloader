//! A hand-over that asks to be queued (RD-1540-04): `enqueue` on `collector/batches` and
//! `capture/batches`.
//!
//! The links take the whole LinkGrabber way, and once their check is done the ones that came out
//! online are queued with their package; whatever needs a look stays in the LinkGrabber, and so
//! does everything that was there before. One local server answers every file and `404`s the
//! ones whose name says `gone`. The links are the person's own (`manual`): a link a program sent
//! keeps to the address rule and is never requested on this machine, where the server listens.

use axum::{extract::Request, http::StatusCode};
use serde_json::{Value, json};

use crate::common::{
    self, WAIT, eventually_ok, get_json, post_capture, post_json, wait_for_candidates_ready,
};

/// Every path is a file but those with `gone` in their name, which are not found.
async fn serve() -> rd_testkit::TestServer {
    let app = axum::Router::new().fallback(|request: Request| async move {
        if request.uri().path().contains("gone") {
            return rd_testkit::respond(StatusCode::NOT_FOUND, &[], "");
        }
        rd_testkit::respond(
            StatusCode::OK,
            &[
                ("content-type", "application/octet-stream".to_owned()),
                ("accept-ranges", "bytes".to_owned()),
            ],
            rd_testkit::payload(4_096),
        )
    });
    rd_testkit::serve(app).await
}

/// Hands `urls` over as one package, the person's own way.
async fn hand_over(router: &axum::Router, urls: &[String], package: &str, enqueue: bool) {
    let (status, body) = post_json(
        router,
        "/api/v1/collector/batches",
        json!({
            "text": urls.join("\n"),
            "source": "manual",
            "source_label": null,
            "package_name": package,
            "password": null,
            "enqueue": enqueue,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// The queue's rows once there are `count` of them.
async fn queued(router: &axum::Router, count: usize) -> Vec<Value> {
    let what = format!("the queue never held {count} rows");
    eventually_ok(WAIT, &what, || async move {
        let (_, rows) = get_json(router, "/api/v1/downloads").await;
        let rows = rows.as_array().cloned().unwrap_or_default();
        if rows.len() == count {
            Ok(rows)
        } else {
            Err(Value::Array(rows))
        }
    })
    .await
}

/// The LinkGrabber's links by address, with their state.
async fn waiting(router: &axum::Router) -> Vec<(String, String)> {
    let (_, candidates) = get_json(router, "/api/v1/collector/candidates").await;
    let mut links: Vec<(String, String)> = candidates
        .as_array()
        .expect("candidates")
        .iter()
        .filter(|candidate| candidate["state"] != "enqueued")
        .map(|candidate| {
            (
                candidate["url"].as_str().unwrap_or_default().to_owned(),
                candidate["state"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    links.sort();
    links
}

fn sources(rows: &[Value]) -> Vec<&str> {
    let mut sources: Vec<&str> = rows
        .iter()
        .filter_map(|row| row["source"].as_str())
        .collect();
    sources.sort_unstable();
    sources
}

/// The acceptance case, both ways: with `enqueue` the online link is queued and the offline one
/// waits in the LinkGrabber; without it both wait there.
#[tokio::test]
async fn with_enqueue_the_online_link_is_queued_and_the_offline_one_waits() {
    let server = serve().await;
    let (online, offline) = (server.url("/release.bin"), server.url("/gone.bin"));

    let directory = tempfile::tempdir().expect("tempdir");
    let router = common::parked_harness(directory.path()).await.router;
    hand_over(&router, &[online.clone(), offline.clone()], "Mixed", true).await;
    let rows = queued(&router, 1).await;
    assert_eq!(sources(&rows), [online.as_str()], "{rows:?}");
    wait_for_candidates_ready(&router).await;
    assert_eq!(
        waiting(&router).await,
        [(offline.clone(), "offline".to_owned())]
    );

    let directory = tempfile::tempdir().expect("tempdir");
    let router = common::parked_harness(directory.path()).await.router;
    hand_over(&router, &[online.clone(), offline.clone()], "Mixed", false).await;
    wait_for_candidates_ready(&router).await;
    let (_, rows) = get_json(&router, "/api/v1/downloads").await;
    assert_eq!(rows, json!([]), "nothing is queued without the flag");
    assert_eq!(
        waiting(&router).await,
        [
            (offline, "offline".to_owned()),
            (online, "online".to_owned())
        ]
    );
}

/// A package that was in the LinkGrabber before stays as it was, and a link of the hand-over that
/// is already there is a duplicate and waits beside it.
#[tokio::test]
async fn what_was_there_before_and_a_duplicate_stay_in_the_linkgrabber() {
    let server = serve().await;
    let (earlier, fresh) = (server.url("/earlier.bin"), server.url("/fresh.bin"));
    let directory = tempfile::tempdir().expect("tempdir");
    let router = common::parked_harness(directory.path()).await.router;
    hand_over(&router, std::slice::from_ref(&earlier), "Earlier", false).await;
    wait_for_candidates_ready(&router).await;

    hand_over(&router, &[earlier.clone(), fresh.clone()], "Later", true).await;
    let rows = queued(&router, 1).await;
    assert_eq!(sources(&rows), [fresh.as_str()], "{rows:?}");
    // The duplicate is stored with its mark, claimed for its check (`checking`) and given the
    // mark back: "no link is checking" holds before the claim too, so one look after it can
    // fall into the check (RD-1580-03, RD-1580-10). Asked until the mark is back.
    let settled = [
        (earlier.clone(), "duplicate".to_owned()),
        (earlier, "online".to_owned()),
    ];
    let (router, settled) = (&router, &settled[..]);
    eventually_ok(WAIT, "the duplicate never settled", || async move {
        let links = waiting(router).await;
        (links == settled).then_some(()).ok_or(format!("{links:?}"))
    })
    .await;
}

/// A LinkFilter rule that hides a link and a category rule work as they do without the flag: the
/// hidden link is not queued, and the package goes into the category's folder.
#[tokio::test]
async fn a_hiding_filter_and_a_category_rule_apply_as_without_the_flag() {
    let server = serve().await;
    let (film, notes) = (server.url("/film.bin"), server.url("/notes.nfo"));
    let directory = tempfile::tempdir().expect("tempdir");
    let router = common::parked_harness(directory.path()).await.router;
    let media = directory.path().join("media");
    std::fs::create_dir_all(&media).expect("media");
    let (status, root) = post_json(
        &router,
        "/api/v1/storage-roots",
        json!({ "name": "Main", "path": media.to_string_lossy(), "is_default": true }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{root}");
    let (status, category) = post_json(
        &router,
        "/api/v1/categories",
        json!({
            "name": "Films",
            "color": "#336699",
            "storage_root_id": root["id"],
            "relative_path": "films",
            "is_default": false,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{category}");
    let (status, rule) = post_json(
        &router,
        "/api/v1/category-rules",
        json!({
            "name": "films",
            "priority": 10,
            "source": null,
            "domain": null,
            "protocol": null,
            "extension": "bin",
            "mime_type": null,
            "name_regex": null,
            "category_id": category["id"],
            "enabled": true,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rule}");
    let (status, filter) = post_json(
        &router,
        "/api/v1/link-filters",
        json!({
            "name": "nfo",
            "action": "hide",
            "name_pattern": r"(?i)\.nfo$",
            "name_syntax": "regex",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{filter}");

    hand_over(&router, &[film.clone(), notes.clone()], "Release", true).await;
    let rows = queued(&router, 1).await;
    assert_eq!(sources(&rows), [film.as_str()], "{rows:?}");
    let (_, packages) = get_json(&router, "/api/v1/packages").await;
    let package = &packages[0];
    assert_eq!(package["category_id"], category["id"], "{packages}");
    let destination = package["destination"].as_str().unwrap_or_default();
    assert!(
        std::path::Path::new(destination).ends_with("films/Release"),
        "{packages}"
    );
    wait_for_candidates_ready(&router).await;
    assert_eq!(waiting(&router).await, [(notes, "online".to_owned())]);
}

/// Over the capture door `enqueue` needs `capture:queue`: a token without it is refused with the
/// scope's code before a link is stored.
#[tokio::test]
async fn a_capture_token_without_queue_control_is_refused_and_nothing_is_stored() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = common::test_router(directory.path()).await;
    let (status, body) = post_capture(
        &router,
        json!({
            "text": "https://files.example.invalid/release.bin",
            "source": "browser_extension",
            "enqueue": true,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "auth.scope_insufficient", "{body}");
    assert_eq!(body["params"]["scope"], "capture:queue", "{body}");
    let (_, candidates) = get_json(&router, "/api/v1/collector/candidates").await;
    assert_eq!(candidates, json!([]), "nothing was stored");

    // The same hand-over without the flag is the plain intake it always was.
    let (status, body) = post_capture(
        &router,
        json!({
            "text": "https://files.example.invalid/release.bin",
            "source": "browser_extension",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}
