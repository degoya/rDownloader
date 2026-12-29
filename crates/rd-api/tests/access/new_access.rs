//! A signed-in session types the password again before it hands out an API token, widens one or
//! pairs a device (RD-1750-06). A token that mints within its own ceiling is not asked, and
//! neither is this machine while its login is switched off.

use crate::common;

use axum::http::{StatusCode, header};
use common::{API_BEARER, Harness, auth_harness, post_json_with_cookie, sign_in};
use rd_core::{SignedDuration, Timestamp};
use serde_json::{Value, json};

const PASSWORD: &str = "correct-horse-battery";
const TOKENS: &str = "/api/v1/api-tokens";
const PAIR: &str = "/api/v1/capture/pair";

async fn patch(harness: &Harness, uri: &str, session: &str, body: Value) -> (StatusCode, Value) {
    let request = common::request_to("PATCH", uri)
        .header(header::COOKIE, format!("rd_session={session}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .expect("request");
    common::send(&harness.router, request).await
}

/// Makes the open sessions ones signed in to with `method`, `minutes` ago.
async fn signed_in_with(harness: &Harness, method: &str, minutes: i64) {
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}", harness.database_path.display()))
        .await
        .expect("pool");
    sqlx::query("UPDATE sessions SET signed_in_with = ?, created_at = ?")
        .bind(method)
        .bind(Timestamp::now() - SignedDuration::from_mins(minutes))
        .execute(&pool)
        .await
        .expect("update");
    pool.close().await;
}

#[tokio::test]
async fn a_session_needs_the_password_for_a_token_and_for_a_device() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = auth_harness(directory.path()).await;
    let session = sign_in(&harness.router, PASSWORD).await;
    for uri in [TOKENS, PAIR] {
        // More often than the sign-in limiter forgives: leaving it out is no wrong guess.
        for _ in 0..12 {
            let (status, body) =
                post_json_with_cookie(&harness.router, uri, &session, json!({ "label": "a" }))
                    .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{uri}: {body}");
            assert_eq!(body["code"], "auth.confirmation_required", "{uri}");
            assert_eq!(body["params"]["minutes"], "10", "{uri}: {body}");
        }
        let wrong = json!({ "label": "a", "password": "not-the-password" });
        let (status, body) = post_json_with_cookie(&harness.router, uri, &session, wrong).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}: {body}");
        let right = json!({ "label": "a", "password": PASSWORD });
        let (status, body) = post_json_with_cookie(&harness.router, uri, &session, right).await;
        assert_eq!(status, StatusCode::CREATED, "{uri}: {body}");
        assert!(!body.to_string().contains(PASSWORD));
    }
}

#[tokio::test]
async fn only_an_added_area_needs_the_password() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = auth_harness(directory.path()).await;
    let session = sign_in(&harness.router, PASSWORD).await;
    let minted = json!({ "label": "a", "scopes": ["api:queue"], "password": PASSWORD });
    let (_, body) = post_json_with_cookie(&harness.router, TOKENS, &session, minted).await;
    let uri = format!("{TOKENS}/{}", body["token"]["id"].as_str().expect("id"));

    let (status, body) = patch(&harness, &uri, &session, json!({ "scopes": ["api:read"] })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let wider = json!({ "scopes": ["api:secrets"] });
    let (status, body) = patch(&harness, &uri, &session, wider).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "auth.confirmation_required");
    let wider = json!({ "scopes": ["api:secrets"], "password": PASSWORD });
    let (status, body) = patch(&harness, &uri, &session, wider).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// Who signs in without a password may have done so a moment ago instead.
#[tokio::test]
async fn a_fresh_sign_in_without_a_password_stands_in_for_it() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = auth_harness(directory.path()).await;
    let session = sign_in(&harness.router, PASSWORD).await;
    for (method, minutes, expected) in [
        ("passkey", 9, StatusCode::CREATED),
        ("provider", 9, StatusCode::CREATED),
        ("passkey", 11, StatusCode::FORBIDDEN),
        ("provider", 11, StatusCode::FORBIDDEN),
        // A clock that stood ahead proves nothing.
        ("passkey", -60, StatusCode::FORBIDDEN),
        ("password", 1, StatusCode::FORBIDDEN),
    ] {
        signed_in_with(&harness, method, minutes).await;
        let body = json!({ "label": "a" });
        let (status, body) = post_json_with_cookie(&harness.router, PAIR, &session, body).await;
        assert_eq!(status, expected, "{method} {minutes}: {body}");
    }
}

#[tokio::test]
async fn a_token_and_a_switched_off_login_are_not_asked() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = auth_harness(directory.path()).await;
    let body = json!({ "label": "a" });
    let (status, answer) =
        common::post_with_bearer(&harness.router, TOKENS, API_BEARER, body.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let (status, answer) = common::post_json(&harness.router, PAIR, body).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
}

/// Switching the sign-in off makes everybody on this machine the administrator, so it is a way in
/// that outlives the session like a token.
#[tokio::test]
async fn switching_the_sign_in_off_needs_the_password() {
    const SETTINGS: &str = "/api/v1/settings";
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = auth_harness(directory.path()).await;
    let session = sign_in(&harness.router, PASSWORD).await;
    let off = json!({ "admin_login_disabled": true, "max_retries": 7 });
    let (status, body) = patch(&harness, SETTINGS, &session, off.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "auth.confirmation_required");
    let mut wrong = off.clone();
    wrong["password"] = json!("not-the-password");
    let (status, body) = patch(&harness, SETTINGS, &session, wrong).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    // The whole document is no way around it.
    let (_, mut document) = common::get_with_cookie(&harness.router, SETTINGS, &session).await;
    assert_eq!(document["admin_login_disabled"], false);
    assert_ne!(document["max_retries"], 7, "saved although refused");
    document["admin_login_disabled"] = json!(true);
    let request = common::request_to("PUT", SETTINGS)
        .header(header::COOKIE, format!("rd_session={session}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(document.to_string()))
        .expect("request");
    let (status, body) = common::send(&harness.router, request).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "auth.confirmation_required");
    // Nor is something that is no password.
    for value in [Value::Null, json!(7), json!("")] {
        let mut odd = off.clone();
        odd["password"] = value;
        let (status, body) = patch(&harness, SETTINGS, &session, odd).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    }

    // Every other setting is saved as before, and the password never comes back.
    let other = json!({ "max_retries": 7 });
    let (status, body) = patch(&harness, SETTINGS, &session, other).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut right = off;
    right["password"] = json!(PASSWORD);
    let (status, body) = patch(&harness, SETTINGS, &session, right).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["admin_login_disabled"], true);
    assert!(!body.to_string().contains(PASSWORD));
    let stored = harness.database.get_setting("service.settings").await;
    let stored = stored.expect("read").expect("stored");
    assert!(!stored.to_string().contains(PASSWORD));
    // Switching it back on takes none.
    let on = json!({ "admin_login_disabled": false });
    let (status, body) = patch(&harness, SETTINGS, &session, on).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn a_fresh_passkey_sign_in_may_switch_the_sign_in_off() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = auth_harness(directory.path()).await;
    let session = sign_in(&harness.router, PASSWORD).await;
    let off = json!({ "admin_login_disabled": true });
    signed_in_with(&harness, "passkey", 11).await;
    let (status, body) = patch(&harness, "/api/v1/settings", &session, off.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    signed_in_with(&harness, "passkey", 9).await;
    let (status, body) = patch(&harness, "/api/v1/settings", &session, off).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}
