//! Staying signed in on a device (RD-1750-05): the choice at the sign-in, the renewal of the
//! cookie, and what a copied cookie leads to.

use crate::common;

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, header};
use common::{Harness, auth_harness, get_with_cookie, post_json_with_cookie, sign_in};
use rd_core::{SignedDuration, Timestamp};
use serde_json::{Value, json};

const PASSWORD: &str = "correct-horse-battery";
const YEAR_AND_MORE: &str = "Max-Age=34560000";

/// Sends JSON with the headers a browser and a test add; answers with the raw headers too.
async fn send(
    harness: &Harness,
    uri: &str,
    headers: &[(&str, &str)],
    body: Value,
) -> (StatusCode, HeaderMap, Value) {
    let mut request =
        common::request_to("POST", uri).header(header::CONTENT_TYPE, "application/json");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request.body(Body::from(body.to_string())).expect("request");
    let (status, headers, bytes) = common::send_raw(&harness.router, request).await;
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, body)
}

fn cookie_header(token: &str) -> String {
    format!("rd_session={token}")
}

/// Signs in and asks to stay, from a browser that holds `before`.
async fn stay(harness: &Harness, before: Option<&str>) -> (String, String) {
    let held = before.map(cookie_header);
    let headers: Vec<(&str, &str)> = held.iter().map(|value| ("cookie", &**value)).collect();
    let (status, headers, body) = send(
        harness,
        "/api/v1/auth/login",
        &headers,
        json!({ "password": PASSWORD, "stay_signed_in": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let raw = headers[header::SET_COOKIE].to_str().expect("cookie");
    (
        common::session_cookie(&headers).expect("a session"),
        raw.to_owned(),
    )
}

/// `POST /auth/session/renew`: the status, the body and the new token, if one came.
async fn renew(harness: &Harness, token: &str) -> (StatusCode, Value, Option<String>) {
    let held = cookie_header(token);
    let (status, headers, body) = send(
        harness,
        "/api/v1/auth/session/renew",
        &[("cookie", &held)],
        json!({}),
    )
    .await;
    if status == StatusCode::OK {
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    }
    (status, body, common::session_cookie(&headers))
}

/// Moves stored moments into the past; the service has no way to.
async fn age(harness: &Harness, statement: &str, minutes: i64) {
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}", harness.database_path.display()))
        .await
        .expect("pool");
    sqlx::query(sqlx::AssertSqlSafe(statement))
        .bind(Timestamp::now() - SignedDuration::from_mins(minutes))
        .execute(&pool)
        .await
        .expect("age");
    pool.close().await;
}

const SIGNED_IN: &str = "UPDATE sessions SET created_at = ?1, renewed_at = NULL";
const USED: &str = "UPDATE sessions SET last_used_at = ?1";
const HANDED_OUT: &str = "UPDATE session_marks SET issued_at = ?1 WHERE spent_at IS NULL";
const REPLACED: &str = "UPDATE session_marks SET spent_at = ?1 WHERE spent_at IS NOT NULL";
const DAYS: i64 = 24 * 60;

async fn opens(harness: &Harness, token: &str) -> bool {
    let (status, _) = get_with_cookie(&harness.router, "/api/v1/sessions", token).await;
    assert!(
        status == StatusCode::OK || status == StatusCode::UNAUTHORIZED,
        "{status}"
    );
    status == StatusCode::OK
}

async fn status_of(harness: &Harness, token: &str) -> Value {
    get_with_cookie(&harness.router, "/api/v1/auth/status", token)
        .await
        .1
}

/// The records of sessions ended as copied, with the reason of each.
async fn copies(harness: &Harness) -> Vec<String> {
    harness
        .database
        .query_audit_records(&rd_db::AuditQuery {
            action: Some(rd_core::AuditAction::SessionRevoked),
            limit: 200,
            ..rd_db::AuditQuery::default()
        })
        .await
        .expect("audit")
        .into_iter()
        .filter(|record| record.details.get("scope").map(String::as_str) == Some("copied"))
        .map(|record| record.details["reason"].clone())
        .collect()
}

async fn harness() -> (tempfile::TempDir, Harness) {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = auth_harness(directory.path()).await;
    // The setup, and a password to sign in with.
    sign_in(&harness.router, PASSWORD).await;
    (directory, harness)
}

/// Puts a session a day on and renews it: what the browser holds afterwards.
async fn renewed(harness: &Harness, token: &str) -> String {
    age(harness, SIGNED_IN, 25 * 60).await;
    let (status, body, fresh) = renew(harness, token).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "stays_signed_in": true, "renewed": true }));
    fresh.expect("a new cookie")
}

#[tokio::test]
async fn the_choice_outlives_the_limits_and_nobody_gets_it_unasked() {
    let (_directory, harness) = harness().await;
    let ordinary = sign_in(&harness.router, PASSWORD).await;
    let (staying, cookie) = stay(&harness, None).await;
    assert!(cookie.contains(YEAR_AND_MORE), "{cookie}");
    assert_eq!(
        status_of(&harness, &ordinary).await["stays_signed_in"],
        false
    );
    let status = status_of(&harness, &staying).await;
    assert_eq!(status["stays_signed_in"], true, "{status}");
    assert_eq!(status["stay_offered"], true);

    age(&harness, SIGNED_IN, 200 * DAYS).await;
    age(&harness, USED, 20 * DAYS).await;
    assert!(!opens(&harness, &ordinary).await);
    assert!(opens(&harness, &staying).await);
    let (_, sessions) = get_with_cookie(&harness.router, "/api/v1/sessions", &staying).await;
    assert_eq!(sessions.as_array().map(Vec::len), Some(1), "{sessions}");
    assert_eq!(sessions[0]["stays"], true, "{sessions}");
}

/// N2: an open tab asks now and then, and must not carry an ordinary session past its idle limit.
#[tokio::test]
async fn a_renewal_neither_renews_nor_touches_an_ordinary_session() {
    let (_directory, harness) = harness().await;
    let token = sign_in(&harness.router, PASSWORD).await;
    age(&harness, SIGNED_IN, 3 * DAYS).await;
    age(&harness, USED, 11 * 60).await;
    let (status, body, fresh) = renew(&harness, &token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "stays_signed_in": false, "renewed": false }));
    assert_eq!(fresh, None);
    let used = harness
        .database
        .list_sessions(rd_core::SessionLimits::default())
        .await
        .expect("sessions")
        .iter()
        .map(|session| session.last_used_at)
        .max()
        .expect("one");
    assert!(Timestamp::now() - used > SignedDuration::from_hours(10));
}

#[tokio::test]
async fn a_new_cookie_comes_once_a_day_and_holds_from_its_first_use() {
    let (_directory, harness) = harness().await;
    let (first, _) = stay(&harness, None).await;
    let (_, body, fresh) = renew(&harness, &first).await;
    assert_eq!(body, json!({ "stays_signed_in": true, "renewed": false }));
    assert_eq!(fresh, None);

    let second = renewed(&harness, &first).await;
    assert!(
        opens(&harness, &first).await,
        "the answer may have been lost"
    );
    assert!(opens(&harness, &second).await);
    assert!(
        opens(&harness, &first).await,
        "a request that was on its way"
    );
    age(&harness, REPLACED, 10).await;
    assert!(!opens(&harness, &first).await);
    assert!(opens(&harness, &second).await, "a late request ended it");
    assert!(copies(&harness).await.is_empty());
}

#[tokio::test]
async fn a_cookie_replaced_long_ago_ends_the_session_once_and_leaves_a_notice() {
    let (_directory, harness) = harness().await;
    let (first, _) = stay(&harness, None).await;
    let second = renewed(&harness, &first).await;
    assert!(opens(&harness, &second).await);
    age(&harness, REPLACED, 90).await;
    assert!(!opens(&harness, &first).await);
    assert!(!opens(&harness, &second).await, "the other holder stayed");
    assert!(!opens(&harness, &first).await);
    assert_eq!(copies(&harness).await, ["replaced_mark"]);

    let anonymous = common::get_json(&harness.router, "/api/v1/auth/status")
        .await
        .1;
    assert!(anonymous.get("copied_session_at").is_none(), "{anonymous}");
    let (token, _) = stay(&harness, None).await;
    assert!(status_of(&harness, &token).await["copied_session_at"].is_string());
    let request = common::request_to("DELETE", "/api/v1/sessions/copied")
        .header(header::COOKIE, cookie_header(&token))
        .body(Body::empty())
        .expect("request");
    let (status, _, _) = common::send_raw(&harness.router, request).await;
    assert_eq!(status, StatusCode::OK);
    let read = status_of(&harness, &token).await;
    assert!(read.get("copied_session_at").is_none(), "{read}");
}

/// N1: whoever copied the cookie renews first. The person it was taken from is refused ten
/// minutes later, signs in again, and with that the copy is over.
#[tokio::test]
async fn signing_in_again_ends_the_session_that_ran_on_without_this_browser() {
    let (_directory, harness) = harness().await;
    let (mine, _) = stay(&harness, None).await;
    let taken = renewed(&harness, &mine).await;
    assert!(opens(&harness, &taken).await);
    age(&harness, REPLACED, 10).await;
    assert!(!opens(&harness, &mine).await);
    assert!(opens(&harness, &taken).await);

    let (again, _) = stay(&harness, Some(&mine)).await;
    assert!(
        !opens(&harness, &taken).await,
        "the copy outlived the sign-in"
    );
    assert!(opens(&harness, &again).await);
    assert_eq!(copies(&harness).await, ["replaced_mark"]);
    assert!(status_of(&harness, &again).await["copied_session_at"].is_string());
}

/// A sign-in in a browser that is still signed in replaces that session, without an alarm.
#[tokio::test]
async fn signing_in_replaces_the_session_of_the_same_browser() {
    let (_directory, harness) = harness().await;
    let (before, _) = stay(&harness, None).await;
    let (after, _) = stay(&harness, Some(&before)).await;
    assert!(!opens(&harness, &before).await);
    assert!(opens(&harness, &after).await);
    assert!(copies(&harness).await.is_empty());
}

/// H1: throwing every new cookie away does not hide the copy for ever.
#[tokio::test]
async fn cookies_that_are_never_used_end_the_session() {
    let (_directory, harness) = harness().await;
    let (token, _) = stay(&harness, None).await;
    age(&harness, SIGNED_IN, 25 * 60).await;
    for _ in 0..rd_core::MARK_ISSUE_LIMIT {
        let (_, body, _) = renew(&harness, &token).await;
        assert_eq!(body["renewed"], true, "{body}");
        age(&harness, HANDED_OUT, 6).await;
    }
    assert!(opens(&harness, &token).await);
    let (status, body, _) = renew(&harness, &token).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["code"], "auth.session_required");
    assert!(!opens(&harness, &token).await);
    assert_eq!(copies(&harness).await, ["unused_marks"]);
}

#[tokio::test]
async fn a_renewal_takes_the_cookie_only_and_no_page_of_another_site() {
    let (_directory, harness) = harness().await;
    let (token, _) = stay(&harness, None).await;
    age(&harness, SIGNED_IN, 25 * 60).await;
    let bearer = format!("Bearer {token}");
    let (status, _, _) = send(
        &harness,
        "/api/v1/auth/session/renew",
        &[("authorization", &bearer)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let held = cookie_header(&token);
    let foreign = [("cookie", &*held), ("origin", "https://elsewhere.example")];
    for uri in ["/api/v1/auth/session/renew", "/api/v1/auth/oidc/start"] {
        let (status, headers, body) = send(&harness, uri, &foreign, json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri}: {body}");
        assert!(headers.get(header::SET_COOKIE).is_none(), "{uri}");
    }
}

/// M1: a request that was on its way with the old cookie signs out the others, not itself; and a
/// sign-out with it ends the session rather than only the cookie.
#[tokio::test]
async fn an_old_cookie_on_its_way_names_its_session_to_both_sign_outs() {
    let (_directory, harness) = harness().await;
    let (first, _) = stay(&harness, None).await;
    let other = sign_in(&harness.router, PASSWORD).await;
    let second = renewed(&harness, &first).await;
    assert!(opens(&harness, &second).await);
    let router = &harness.router;
    let (status, _) =
        post_json_with_cookie(router, "/api/v1/sessions/revoke-others", &first, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert!(opens(&harness, &second).await, "it ended itself");
    assert!(!opens(&harness, &other).await);
    let (status, _) = post_json_with_cookie(router, "/api/v1/auth/logout", &first, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!opens(&harness, &second).await, "it lives on unseen");
}

#[tokio::test]
async fn switching_the_choice_off_makes_them_ordinary_for_good() {
    let (_directory, harness) = harness().await;
    let (old, _) = stay(&harness, None).await;
    age(&harness, SIGNED_IN, 45 * DAYS).await;
    age(&harness, "UPDATE sessions SET expires_at = ?1", 15 * DAYS).await;
    let (young, _) = stay(&harness, None).await;
    let set = |allowed: bool| {
        let body = json!({ "session_stay_signed_in": allowed, "admin_login_disabled": false });
        let request = common::request_to("PATCH", "/api/v1/settings")
            .header(header::COOKIE, cookie_header(&young))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .expect("request");
        let router = harness.router.clone();
        async move {
            let (status, _, bytes) = common::send_raw(&router, request).await;
            let body = String::from_utf8_lossy(&bytes);
            assert_eq!(status, StatusCode::OK, "{body}");
        }
    };
    assert!(opens(&harness, &old).await);
    set(false).await;
    assert!(!opens(&harness, &old).await);
    let status = status_of(&harness, &young).await;
    assert_eq!(status["authenticated"], true);
    assert_eq!(status["stay_offered"], false);
    assert_eq!(status["stays_signed_in"], false);
    // Asked for all the same: the sign-in works, and the session is an ordinary one.
    let (asked, cookie) = stay(&harness, None).await;
    assert!(!cookie.contains(YEAR_AND_MORE), "{cookie}");
    assert_eq!(status_of(&harness, &asked).await["stays_signed_in"], false);

    set(true).await;
    assert!(!opens(&harness, &old).await, "it came back to life");
    assert_eq!(status_of(&harness, &young).await["stays_signed_in"], false);
}

/// The browser the password is changed in keeps the choice; every other session is over.
#[tokio::test]
async fn a_password_change_keeps_the_choice_of_its_own_browser_only() {
    let (_directory, harness) = harness().await;
    let (mine, _) = stay(&harness, None).await;
    let (other, _) = stay(&harness, None).await;
    let held = cookie_header(&mine);
    let (status, headers, body) = send(
        &harness,
        "/api/v1/auth/password",
        &[("cookie", &held)],
        json!({ "current_password": PASSWORD, "new_password": "another-good-one" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let fresh = common::session_cookie(&headers).expect("a session");
    assert_eq!(status_of(&harness, &fresh).await["stays_signed_in"], true);
    assert!(!opens(&harness, &mine).await);
    assert!(!opens(&harness, &other).await);
}
