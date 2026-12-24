//! RD-1650-08 over MCP: no tool takes a credential, so an edit that moves a row with one to
//! another address is refused with the code and the field REST answers; one that keeps the address
//! keeps the credential.

use axum::{Router, http::StatusCode};
use serde_json::{Value, json};

use super::{API_BEARER, CANARY, envelope, handshake, installation, ok};
use crate::common;

/// The code and the field of a tool call that must fail inside its handler.
async fn asks_again(router: &Router, session: &str, name: &str, arguments: Value, field: &str) {
    let answer = envelope(router, API_BEARER, session, name, &arguments).await;
    assert_eq!(answer["result"]["isError"], true, "{name}: {answer}");
    let text = answer["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    let error: Value = serde_json::from_str(text).expect("error JSON");
    assert_eq!(
        error["code"], "credentials.address_changed",
        "{name}: {error}"
    );
    assert_eq!(error["params"]["field"], field, "{name}: {error}");
}

/// Creates a row with a credential where one is entered, over REST; answers its id.
async fn entered(router: &Router, uri: &str, body: Value) -> String {
    let (status, created) = common::post_with_bearer(router, uri, API_BEARER, body).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    created["id"].as_str().expect("id").to_owned()
}

/// The id of the one row a REST list holds.
async fn only(router: &Router, uri: &str) -> String {
    let (status, rows) = common::get_with_bearer(router, uri, API_BEARER).await;
    assert_eq!(status, StatusCode::OK, "{rows}");
    rows[0]["id"].as_str().expect("id").to_owned()
}

#[tokio::test]
async fn update_account_keeps_the_credential_with_its_provider() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = installation(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;
    let id = only(&router, "/api/v1/accounts").await;

    let moved = json!({ "id": id, "provider": "another-provider" });
    asks_again(&router, &session, "update_account", moved, "secret").await;
}

#[tokio::test]
async fn update_usenet_server_keeps_the_password_with_its_server() {
    const TOOL: &str = "update_usenet_server";
    let directory = tempfile::tempdir().expect("tempdir");
    let router = installation(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;
    let id = only(&router, "/api/v1/usenet/servers").await;

    for moved in [
        json!({ "id": id, "host": "news-b.example" }),
        json!({ "id": id, "port": 443 }),
        json!({ "id": id, "tls": false }),
    ] {
        asks_again(&router, &session, TOOL, moved, "password").await;
    }
    let renamed = json!({ "id": id, "name": "News 2", "host": "NEWS.invalid" });
    let saved = ok(&router, &session, TOOL, renamed).await;
    assert_eq!(saved["has_password"], true, "{saved}");
}

#[tokio::test]
async fn update_notification_target_keeps_the_secret_with_its_server() {
    const TOOL: &str = "update_notification_target";
    let directory = tempfile::tempdir().expect("tempdir");
    let router = installation(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;
    let mail = json!({
        "name": "Mail", "kind": "smtp", "endpoint": "mail-a.example", "secret": CANARY,
        "config": { "from": "rd@example.org", "to": ["me@example.org"], "username": "rd" },
    });
    let id = entered(&router, "/api/v1/notifications/targets", mail).await;

    for moved in [
        json!({ "id": id, "endpoint": "mail-b.example" }),
        json!({ "id": id, "config": { "port": 2525 } }),
        json!({ "id": id, "kind": "apprise" }),
    ] {
        asks_again(&router, &session, TOOL, moved, "secret").await;
    }
    let renamed = json!({ "id": id, "name": "Mail 2", "endpoint": "Mail-A.example" });
    let saved = ok(&router, &session, TOOL, renamed).await;
    assert_eq!(saved["has_secret"], true, "{saved}");
}

#[tokio::test]
async fn update_subscription_keeps_the_key_with_its_server() {
    const TOOL: &str = "update_subscription";
    let directory = tempfile::tempdir().expect("tempdir");
    let router = installation(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;
    let definition = |url: &str| json!({ "name": "Indexer", "url": url, "kind": "indexer" });
    let mut keyed = definition("https://api-a.example/api");
    keyed["api_key"] = json!(CANARY);
    let id = entered(&router, "/api/v1/subscriptions", keyed).await;

    let moved = json!({ "id": id, "definition": definition("https://api-b.example/api") });
    asks_again(&router, &session, TOOL, moved, "api_key").await;
    let same = definition("https://api-a.example/api?cat=5000");
    let saved = ok(
        &router,
        &session,
        TOOL,
        json!({ "id": id, "definition": same }),
    )
    .await;
    assert_eq!(saved["has_secret"], true, "{saved}");
    // Without the key it may go anywhere, and no credential passes through the tool for it.
    let mut open = definition("https://api-b.example/api");
    open["clear_api_key"] = json!(true);
    let saved = ok(
        &router,
        &session,
        TOOL,
        json!({ "id": id, "definition": open }),
    )
    .await;
    assert_eq!(saved["has_secret"], false, "{saved}");
}
