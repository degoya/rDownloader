//! RD-1650-08: a stored credential belongs to the address it was entered for. An edit that names
//! another host, port, scheme or kind carries the credential again or is refused with
//! `credentials.address_changed` and the field; an edit that keeps the address keeps it. One test
//! per kind of destination; the notification targets are beside this file.

use axum::{Router, http::StatusCode};
use serde_json::{Value, json};

use super::created;
use crate::common;

pub(super) const SECRET: &str = "stored-secret-1650-08";

/// `body` with the fields of `changes` put over it.
pub(super) fn with(body: &Value, changes: Value) -> Value {
    let mut body = body.clone();
    for (key, value) in changes.as_object().expect("an object") {
        body[key] = value.clone();
    }
    body
}

/// The edit is refused, and names the field to enter again.
pub(super) async fn asks_again(router: &Router, uri: &str, body: Value, field: &str) {
    let (status, answer) = common::put_json(router, uri, body.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
    assert_eq!(
        answer["code"], "credentials.address_changed",
        "{body}: {answer}"
    );
    assert_eq!(answer["params"]["field"], field, "{body}: {answer}");
}

/// The edit goes through; `flag` says afterwards whether a credential is stored.
pub(super) async fn saved(router: &Router, uri: &str, body: Value, flag: &str, stored: bool) {
    let (status, answer) = common::put_json(router, uri, body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}: {answer}");
    assert_eq!(answer[flag], stored, "{body}: {answer}");
}

/// The address of the row a create answered with.
pub(super) fn row(list: &str, value: &Value) -> String {
    format!("{list}/{}", value["id"].as_str().expect("id"))
}

#[tokio::test]
async fn a_moved_usenet_server_asks_for_its_password_again() {
    const LIST: &str = "/api/v1/usenet/servers";
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let router = &harness.router;
    let entered = json!({
        "name": "News", "host": "news-a.example", "port": 563, "tls": true, "username": "bob",
        "password": SECRET, "priority": 10, "max_connections": 8, "enabled": true,
    });
    let uri = row(LIST, &created(router, LIST, entered.clone()).await);
    let kept = with(
        &entered,
        json!({ "password": null, "clear_password": false }),
    );

    for moved in [
        json!({ "host": "news-b.example" }),
        json!({ "port": 443 }),
        json!({ "tls": false }),
    ] {
        asks_again(router, &uri, with(&kept, moved), "password").await;
    }

    // The same server, written another way, keeps it.
    let renamed = with(
        &kept,
        json!({ "name": "News 2", "host": "News-A.example." }),
    );
    saved(router, &uri, renamed, "has_password", true).await;
    let moved = with(
        &kept,
        json!({ "host": "news-b.example", "password": SECRET }),
    );
    saved(router, &uri, moved, "has_password", true).await;
    let open = json!({ "host": "news-c.example", "username": null, "clear_password": true });
    saved(router, &uri, with(&kept, open), "has_password", false).await;
}

#[tokio::test]
async fn a_moved_subscription_asks_for_its_key_again() {
    const LIST: &str = "/api/v1/subscriptions";
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let router = &harness.router;
    let entered = json!({
        "name": "Indexer", "url": "https://api-a.example/api?t=search", "kind": "indexer",
        "interval_seconds": 3600, "api_key": SECRET,
    });
    let uri = row(LIST, &created(router, LIST, entered.clone()).await);
    let kept = with(&entered, json!({ "api_key": null }));

    for moved in [
        json!({ "url": "https://api-b.example/api?t=search" }),
        json!({ "url": "https://api-a.example:8443/api?t=search" }),
        json!({ "url": "http://api-a.example/api?t=search" }),
        json!({ "url": "https://api-a.example/owner/name", "kind": "git_release",
                "git_release": { "forge": "gitlab" } }),
    ] {
        asks_again(router, &uri, with(&kept, moved), "api_key").await;
    }

    // Another search at the same server keeps it.
    let searched = json!({ "url": "https://API-A.example:443/api?t=search&cat=5000" });
    saved(router, &uri, with(&kept, searched), "has_secret", true).await;
    let moved = json!({ "url": "https://api-b.example/api", "api_key": SECRET });
    saved(router, &uri, with(&kept, moved), "has_secret", true).await;
}

/// A subscription goes on without a key when the edit says so, or when its new kind takes none.
#[tokio::test]
async fn a_moved_subscription_may_leave_its_key_behind() {
    const LIST: &str = "/api/v1/subscriptions";
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let router = &harness.router;
    let entered = json!({
        "name": "Releases", "url": "https://github.com/owner/name", "kind": "git_release",
        "interval_seconds": 3600, "api_key": SECRET,
    });
    let public = json!({
        "url": "https://gitlab.com/owner/name", "api_key": null, "clear_api_key": true,
    });
    let feed = json!({
        "url": "https://feeds.example/all.xml", "kind": "feed", "api_key": null,
    });
    for (name, changes) in [("Releases", public), ("Releases 2", feed)] {
        let entered = with(&entered, json!({ "name": name }));
        let uri = row(LIST, &created(router, LIST, entered.clone()).await);
        saved(router, &uri, with(&entered, changes), "has_secret", false).await;
    }
}

#[tokio::test]
async fn a_moved_indexer_asks_for_its_key_again() {
    const LIST: &str = "/api/v1/indexers";
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let router = &harness.router;
    let entered = json!({ "name": "Omg", "url": "https://api-a.example/api", "api_key": SECRET });
    let uri = row(LIST, &created(router, LIST, entered.clone()).await);
    let kept = with(&entered, json!({ "api_key": null }));

    for moved in [
        "https://api-b.example/api",
        "https://api-a.example:8443/api",
        "http://api-a.example/api",
    ] {
        asks_again(
            router,
            &uri,
            with(&kept, json!({ "url": moved })),
            "api_key",
        )
        .await;
    }
    let renamed = json!({ "name": "Omg 2", "url": "https://Api-A.example:443/api/v2" });
    saved(router, &uri, with(&kept, renamed), "has_secret", true).await;
    let moved = json!({ "url": "https://api-b.example/api", "api_key": SECRET });
    saved(router, &uri, with(&kept, moved), "has_secret", true).await;
}

#[tokio::test]
async fn a_moved_captcha_solver_asks_for_its_key_again() {
    const CONFIG: &str = "/api/v1/captcha-config";
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let router = &harness.router;
    let entered = json!({
        "solver": "two_captcha_compatible", "endpoint": "https://solver-a.example",
        "api_key": SECRET,
    });
    saved(router, CONFIG, entered, "has_api_key", true).await;

    for moved in ["https://solver-b.example", "https://solver-a.example:8443"] {
        asks_again(router, CONFIG, json!({ "endpoint": moved }), "api_key").await;
        // The test sends the key as well, so it asks for it like the save.
        let (status, answer) = common::post_json(
            router,
            "/api/v1/captcha-config/test",
            json!({ "endpoint": moved }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{moved}: {answer}");
        assert_eq!(answer["code"], "credentials.address_changed", "{answer}");
        assert_eq!(answer["params"]["field"], "api_key", "{answer}");
    }

    let same = json!({ "endpoint": "https://Solver-A.example:443", "manual_enabled": false });
    saved(router, CONFIG, same, "has_api_key", true).await;
    let moved = json!({ "endpoint": "https://solver-b.example", "api_key": SECRET });
    saved(router, CONFIG, moved, "has_api_key", true).await;
    let cleared = json!({ "endpoint": "https://solver-c.example", "clear_api_key": true });
    saved(router, CONFIG, cleared, "has_api_key", false).await;
}

#[tokio::test]
async fn a_moved_auth_profile_asks_for_its_credential_again() {
    const LIST: &str = "/api/v1/auth-profiles";
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let router = &harness.router;
    let entered = json!({
        "name": "Intranet", "scope": "files-a.example", "include_subdomains": false,
        "method": "bearer", "enabled": true, "username": null, "secret": SECRET,
    });
    let uri = row(LIST, &created(router, LIST, entered.clone()).await);
    let kept = with(
        &entered,
        json!({ "secret": null, "clear_certificate": false }),
    );

    // A profile that starts to cover the subdomains reaches hosts it was not entered for.
    for moved in [
        json!({ "scope": "files-b.example" }),
        json!({ "include_subdomains": true }),
    ] {
        asks_again(router, &uri, with(&kept, moved), "secret").await;
    }
    let same = json!({ "name": "Intranet 2", "scope": "Files-A.example/reports" });
    saved(router, &uri, with(&kept, same), "has_secret", true).await;
    let moved = json!({
        "scope": "files-b.example", "include_subdomains": true, "secret": SECRET,
    });
    saved(router, &uri, with(&kept, moved), "has_secret", true).await;
    // Fewer hosts than before need nothing.
    let narrowed = json!({ "scope": "files-b.example" });
    saved(router, &uri, with(&kept, narrowed), "has_secret", true).await;
}

#[tokio::test]
async fn an_account_moved_to_another_provider_asks_for_its_credentials_again() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let router = &harness.router;
    let secret_ref = harness.secrets.put_string(SECRET.to_owned()).await;
    let cookie_ref = harness.secrets.put_string(SECRET.to_owned()).await;
    let account = harness
        .database
        .create_account(rd_db::NewAccount {
            provider: "provider-a".to_owned(),
            label: "Account".to_owned(),
            username: Some("bob".to_owned()),
            credential_mode: None,
            secret_ref: Some(secret_ref.expect("vault")),
            cookie_ref: Some(cookie_ref.expect("vault")),
            proxy_profile_id: None,
            enabled: true,
        })
        .await
        .expect("account");
    let uri = format!("/api/v1/accounts/{}", account.id);
    let kept = json!({
        "provider": "provider-a", "label": "Account", "username": "bob", "secret": null,
        "cookies": null, "clear_secret": false, "clear_cookies": false,
        "proxy_profile_id": null, "enabled": true,
    });
    let moved = with(&kept, json!({ "provider": "provider-b" }));
    asks_again(router, &uri, moved.clone(), "secret").await;
    // Each stored credential for itself: the cookies are asked for too.
    let typed = with(&moved, json!({ "secret": SECRET }));
    asks_again(router, &uri, typed.clone(), "cookies").await;

    // With both answered the edit goes on to the next check: no plugin offers this provider.
    let (status, answer) =
        common::put_json(router, &uri, with(&typed, json!({ "clear_cookies": true }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["code"], "account.provider_unsupported", "{answer}");

    let renamed = with(&kept, json!({ "label": "Account 2" }));
    saved(router, &uri, renamed.clone(), "has_secret", true).await;
    saved(router, &uri, renamed, "has_cookies", true).await;
}
