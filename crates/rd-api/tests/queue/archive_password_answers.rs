//! Answers beyond the reading routes (RD-1640-03): a subscription's items, an NZB import and a
//! history entry added again. A token without `api:queue` sees only whether an archive password
//! is set; a session and a token with `api:queue` or `api:*` read it.

use crate::{archive_password_scope::QUEUE_BEARER, common};

use axum::{
    Router,
    body::Body,
    http::{StatusCode, header},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use common::{
    API_BEARER, CAPTURE_BEARER, Harness, Options, get_with_bearer, post_with_bearer, request_to,
    send,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The other thing those answers leave out for the same callers.
mod shortened_addresses;
mod shortened_names;

const PASSWORD: &str = "rd1640-answered-password";
const INTAKE_BEARER: &str = "test-intake-bearer-token";
const CONFIG_BEARER: &str = "test-config-bearer-token";
const SECRETS_BEARER: &str = "test-secrets-bearer-token";
/// Holds `api:config` and `api:queue`.
const BOTH_BEARER: &str = "test-config-queue-bearer-token";

async fn harness(directory: &std::path::Path) -> Harness {
    let options = Options::default()
        .login()
        .parked()
        .token(QUEUE_BEARER, "api:queue")
        .token(INTAKE_BEARER, "api:intake")
        .token(CONFIG_BEARER, "api:config")
        .token(SECRETS_BEARER, "api:secrets");
    common::harness(directory, options).await
}

/// `stem` with [`PASSWORD`] as its marker.
fn marked(stem: &str) -> String {
    format!("{stem}{{{{{PASSWORD}}}}}")
}

fn item(key: &str, title: String, password: Option<&str>) -> rd_db::NewSubscriptionItem {
    rd_db::NewSubscriptionItem {
        item_key: key.to_owned(),
        url: format!("https://indexer.example.test/get/{title}.nzb")
            .parse()
            .expect("url"),
        title,
        published_at: None,
        duration_seconds: None,
        state: rd_core::SubscriptionItemState::Pending,
        reason: None,
        source_category: None,
        media_type: None,
        attributes: Default::default(),
        password: password.map(str::to_owned),
    }
}

/// The item called `key` on a page.
fn of_key<'a>(page: &'a Value, key: &str) -> &'a Value {
    let items = page["items"].as_array().expect("items");
    let found = items.iter().find(|item| item["item_key"] == key);
    found.unwrap_or_else(|| panic!("{key}: {page}"))
}

#[tokio::test]
async fn a_subscription_s_items_say_only_whether_a_password_is_set() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = harness(directory.path()).await;
    let (router, database) = (&harness.router, &harness.database);
    database
        .create_capture_token(
            rd_core::CaptureTokenId::new(),
            "both".to_owned(),
            hex::encode(Sha256::digest(BOTH_BEARER.as_bytes())),
            vec!["api:config".to_owned(), "api:queue".to_owned()],
        )
        .await
        .expect("token");
    let request = json!({
        "name": "Weekly {{title}}",
        "url": "https://example.test/c/channel",
        "kind": "media",
        "enabled": false,
        "mode": "review",
        "interval_seconds": 3_600,
        "filters": {},
        "backlog": { "mode": "from_now" }
    });
    let uri = "/api/v1/subscriptions";
    let (status, created) = post_with_bearer(router, uri, CONFIG_BEARER, request).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().expect("id");
    let items = vec![
        item("protected", marked("Release"), Some(PASSWORD)),
        item("open", "Open.Release".to_owned(), None),
    ];
    database
        .record_subscription_items(id.parse().expect("id"), items)
        .await
        .expect("items");

    let uri = format!("/api/v1/subscriptions/{id}/items/page?state=all");
    let (status, page) = get_with_bearer(router, &uri, CONFIG_BEARER).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert!(!page.to_string().contains(PASSWORD), "{page}");
    let protected = of_key(&page, "protected");
    assert_eq!(protected["has_password"], true, "{page}");
    assert!(protected.get("password").is_none(), "{page}");
    assert_eq!(protected["title"], "Release{{[redacted]}}", "{page}");
    let address = protected["url"].as_str().expect("url");
    assert!(address.contains("[redacted]"), "{page}");
    let open = of_key(&page, "open");
    assert_eq!(open["has_password"], false, "{page}");
    assert_eq!(open["title"], "Open.Release", "{page}");

    let session = common::sign_in(router, "a-sign-in-password").await;
    let whole = [
        get_with_bearer(router, &uri, BOTH_BEARER).await,
        get_with_bearer(router, &uri, API_BEARER).await,
        common::get_with_cookie(router, &uri, &session).await,
    ];
    for (status, page) in whole {
        assert_eq!(status, StatusCode::OK, "{page}");
        let protected = of_key(&page, "protected");
        assert_eq!(protected["password"], PASSWORD, "{page}");
        assert_eq!(protected["has_password"], true, "{page}");
        assert_eq!(protected["title"], marked("Release"), "{page}");
        assert!(!page.to_string().contains("[redacted]"), "{page}");
        assert_eq!(of_key(&page, "open")["has_password"], false, "{page}");
    }

    // Two braces in a setting are a placeholder: every other `api:config` answer stays whole.
    for uri in [
        "/api/v1/subscriptions".to_owned(),
        format!("/api/v1/subscriptions/{id}"),
    ] {
        let (status, answer) = get_with_bearer(router, &uri, CONFIG_BEARER).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert!(answer.to_string().contains("Weekly {{title}}"), "{answer}");
    }
}

/// A one-file NZB that names [`PASSWORD`] itself; every `key` is another document.
fn nzb(key: &str) -> String {
    format!(
        r#"<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">
  <head><meta type="password">{PASSWORD}</meta></head>
  <file poster="tester" subject="release.bin">
    <groups><group>alt.binaries.test</group></groups>
    <segments><segment bytes="42" number="1">{key}@example.test</segment></segments>
  </file>
</nzb>"#
    )
}

/// A file as the JSON body of an import route.
fn file(name: &str, content: &str) -> Value {
    json!({ "file_name": name, "content": STANDARD.encode(content) })
}

/// The one import of an answer: has a password, and nothing in the answer says which.
fn assert_withheld(what: &str, status: StatusCode, answer: &Value, import: &Value) {
    assert!(status.is_success(), "{what}: {answer}");
    assert_eq!(import["has_password"], true, "{what}: {answer}");
    assert!(import.get("password").is_none(), "{what}: {answer}");
    assert!(!answer.to_string().contains(PASSWORD), "{what}: {answer}");
}

#[tokio::test]
async fn an_nzb_import_is_answered_without_its_password() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = harness(directory.path()).await;
    let router = &harness.router;
    let uri = "/api/v1/nzb/imports";
    let document = nzb("stored");
    let body = || file("Release.nzb", &document);

    let (status, first) = post_with_bearer(router, uri, INTAKE_BEARER, body()).await;
    assert_withheld("new", status, &first, &first);
    // The same file a second time is answered with the import that is there.
    let (status, again) = post_with_bearer(router, uri, INTAKE_BEARER, body()).await;
    assert_eq!(again["duplicate"], true, "{again}");
    assert_withheld("duplicate", status, &again, &again);
    let (status, whole) = post_with_bearer(router, uri, API_BEARER, body()).await;
    assert_eq!(status, StatusCode::CREATED, "{whole}");
    assert_eq!(whole["password"], PASSWORD, "{whole}");

    let links = json!({ "format": "rdownloader-links/1", "packages": [{
        "name": "Links",
        "links": [{ "url": "https://files.example.test/file" }],
        "nzbs": [{ "name": "Release", "content": document }],
    }]});
    let container = file("release.rdlinks", &links.to_string());
    let uri = "/api/v1/containers/import";
    let (status, answer) = post_with_bearer(router, uri, INTAKE_BEARER, container.clone()).await;
    assert_withheld("container", status, &answer, &answer["nzb_imports"][0]);
    let (status, answer) = post_with_bearer(router, uri, API_BEARER, container.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    assert_eq!(answer["nzb_imports"][0]["password"], PASSWORD, "{answer}");

    let uri = "/api/v1/capture/file";
    let (status, answer) = post_with_bearer(router, uri, CAPTURE_BEARER, body()).await;
    assert_withheld("captured", status, &answer, &answer["nzb_imports"][0]);
    let (status, answer) = post_with_bearer(router, uri, CAPTURE_BEARER, container).await;
    let import = &answer["container"]["nzb_imports"][0];
    assert_withheld("captured container", status, &answer, import);

    let (content_type, form) =
        common::multipart("Release.nzb", "application/x-nzb", document.as_bytes());
    let request = request_to("POST", "/api/v1/capture/nzb")
        .header(header::AUTHORIZATION, format!("Bearer {CAPTURE_BEARER}"))
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(form))
        .expect("request");
    let (status, answer) = send(router, request).await;
    assert_withheld("captured NZB", status, &answer, &answer);
}

#[tokio::test]
async fn a_grabbed_release_is_answered_without_its_password() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = harness(directory.path()).await;
    let router = &harness.router;
    let get =
        axum::routing::get(|| async { ([("content-type", "application/x-nzb")], nzb("grabbed")) });
    let server = rd_testkit::serve(Router::new().route("/getnzb", get)).await;
    let base = format!("http://{}", server.addr());
    let indexer = json!({ "name": "Fake", "url": format!("{base}/api"), "api_key": "a-key" });
    let (status, indexer) = post_with_bearer(router, "/api/v1/indexers", API_BEARER, indexer).await;
    assert_eq!(status, StatusCode::CREATED, "{indexer}");
    let grab = json!({ "items": [{
        "indexer_id": indexer["id"],
        "download": format!("{base}/getnzb?id=1"),
        "title": "Release",
    }]});

    let uri = "/api/v1/indexers/grab";
    let (status, answer) = post_with_bearer(router, uri, INTAKE_BEARER, grab.clone()).await;
    assert_withheld("grabbed", status, &answer, &answer["imports"][0]);
    let (status, answer) = post_with_bearer(router, uri, API_BEARER, grab).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["imports"][0]["password"], PASSWORD, "{answer}");
}

#[tokio::test]
async fn a_history_entry_added_again_is_answered_without_its_password() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = harness(directory.path()).await;
    let (router, database) = (&harness.router, &harness.database);
    let request = json!({
        "url": format!("https://files.example.test/{}.rar", marked("Address")),
        "package_name": "Again",
        "paused": true,
    });
    let uri = "/api/v1/downloads";
    let (status, added) = post_with_bearer(router, uri, API_BEARER, request).await;
    assert_eq!(status, StatusCode::CREATED, "{added}");
    let package = added["package_id"].as_str().expect("package");
    let completed = rd_core::PackageState::Completed;
    database
        .set_package_state(package.parse().expect("id"), completed, None, None, None)
        .await
        .expect("finished");
    let download = added["id"].as_str().expect("id").parse().expect("id");
    database.delete_download(download).await.expect("removed");

    let (_, history) = get_with_bearer(router, "/api/v1/history", INTAKE_BEARER).await;
    let id = history[0]["id"].as_i64().expect("an entry");
    let uri = format!("/api/v1/history/{id}/readd");
    let (status, answer) = post_with_bearer(router, &uri, INTAKE_BEARER, json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    assert!(!answer.to_string().contains(PASSWORD), "{answer}");
    let address = answer["candidates"][0]["url"].as_str().expect("url");
    assert!(address.contains("[redacted]"), "{answer}");
    let (status, answer) = post_with_bearer(router, &uri, API_BEARER, json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    assert!(answer.to_string().contains(PASSWORD), "{answer}");
}
