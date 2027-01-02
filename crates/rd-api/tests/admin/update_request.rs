//! Asking a container's update helper for the offered update (RD-1760-04): who may, when it is
//! refused, what ends up in the note, and how the helper's answers show in the status. The helper
//! itself is `scripts/tests/update-helper.sh`.

use std::path::Path;

use axum::http::StatusCode;
use rd_core::Timestamp;
use serde_json::{Value, json};

use crate::common::{
    self, API_BEARER, Harness, auth_harness, get_with_cookie, post_json_with_cookie, sign_in,
};

const PASSWORD: &str = "correct-horse-battery";
const REQUEST: &str = "/api/v1/system/update/request";
const STATUS: &str = "/api/v1/system/update";

/// A signed-in container installation with an offered update and its helper's two folders.
async fn container(directory: &Path) -> (Harness, String) {
    let harness = auth_harness(directory).await;
    let session = sign_in(&harness.router, PASSWORD).await;
    crate::updates::fixture::offers_an_update(&harness).await;
    for folder in ["update/request", "update/status"] {
        std::fs::create_dir_all(directory.join(folder)).expect("folder");
    }
    harness
        .state
        .admin
        .updates
        .use_helper(&directory.join("update"));
    (harness, session)
}

fn helper_says(directory: &Path, blocked: &str) {
    let text = format!(
        "protocol=1\nseen={}\nblocked={blocked}\nuntil=\n",
        Timestamp::now().unix_seconds()
    );
    std::fs::write(directory.join("update/status/helper"), text).expect("status");
}

fn note(directory: &Path) -> Option<String> {
    std::fs::read_to_string(directory.join("update/request/update")).ok()
}

async fn status(harness: &Harness, session: &str) -> Value {
    get_with_cookie(&harness.router, STATUS, session).await.1
}

/// Reads the status until the install reaches `state`, or fails the test.
async fn reaches(harness: &Harness, session: &str, state: &str) -> Value {
    for _ in 0..200 {
        let body = status(harness, session).await;
        if body["install"]["state"] == state {
            return body;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("never reached {state}: {}", status(harness, session).await);
}

#[tokio::test]
async fn the_password_writes_the_backup_and_then_the_note() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (harness, session) = container(directory.path()).await;
    helper_says(directory.path(), "");
    let body = status(&harness, &session).await;
    assert_eq!(body["helper"]["state"], "ready", "{body}");

    let ask = json!({ "password": PASSWORD });
    let (code, body) = post_json_with_cookie(&harness.router, REQUEST, &session, ask.clone()).await;
    assert_eq!(code, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["target_version"], "99.0.0", "{body}");
    reaches(&harness, &session, "waiting").await;

    let written = note(directory.path()).expect("note");
    let lines: Vec<&str> = written.lines().collect();
    assert_eq!(lines.len(), 3, "{written}");
    assert_eq!(lines[2], "version=99.0.0");
    let copies = std::fs::read_dir(directory.path().join("pre-update")).expect("pre-update");
    assert_ne!(copies.count(), 0, "the backup before the update");

    let (code, body) = post_json_with_cookie(&harness.router, REQUEST, &session, ask).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "update.install_running", "{body}");

    // The helper takes the note and says how it went.
    std::fs::remove_file(directory.path().join("update/request/update")).expect("take");
    let now = Timestamp::now().unix_seconds();
    for (state, reason, shown, code) in [
        ("running", "", "installing", Value::Null),
        (
            "rolled_back",
            "not_healthy",
            "rolled_back",
            json!("update.helper_not_healthy"),
        ),
    ] {
        let run = format!(
            "{}\nstate={state}\nreason={reason}\nfrom={}\ntarget=99.0.0\nstarted={now}\nat={now}\n",
            lines[0],
            env!("CARGO_PKG_VERSION"),
        );
        std::fs::write(directory.path().join("update/status/run"), run).expect("run");
        let body = status(&harness, &session).await;
        assert_eq!(body["install"]["state"], shown, "{body}");
        assert_eq!(body["install"]["reason"], code, "{body}");
    }

    // And the update is in the history, once, however often the status is read.
    let history = status(&harness, &session).await["history"].clone();
    assert_eq!(history.as_array().map(Vec::len), Some(1), "{history}");
    assert_eq!(history[0]["from_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(history[0]["to_version"], "99.0.0", "{history}");
    assert_eq!(history[0]["outcome"], "rolled_back", "{history}");
    assert_eq!(history[0]["reason"], "update.helper_not_healthy");
}

#[tokio::test]
async fn only_a_session_with_the_password_may_ask() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (harness, session) = container(directory.path()).await;
    helper_says(directory.path(), "");
    let (code, body) = post_json_with_cookie(&harness.router, REQUEST, &session, json!({})).await;
    assert_eq!(code, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "auth.confirmation_required", "{body}");
    let wrong = json!({ "password": "not-the-password" });
    let (code, body) = post_json_with_cookie(&harness.router, REQUEST, &session, wrong).await;
    assert_eq!(code, StatusCode::UNAUTHORIZED, "{body}");
    // A token with every area, and the password in its hand.
    let (code, body) = common::post_with_bearer(
        &harness.router,
        REQUEST,
        API_BEARER,
        json!({ "password": PASSWORD }),
    )
    .await;
    assert_eq!(code, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "auth.step_up_session_required", "{body}");

    // With the sign-in switched off there is no password to ask for.
    harness.state.access.auth.set_disabled(true);
    let body = status(&harness, &session).await;
    assert_eq!(body["helper"]["state"], "sign_in_off", "{body}");
    let right = json!({ "password": PASSWORD });
    let (code, body) = post_json_with_cookie(&harness.router, REQUEST, &session, right).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "update.helper_sign_in_off", "{body}");
    assert_eq!(note(directory.path()), None);

    let refused = harness
        .database
        .query_audit_records(&rd_db::AuditQuery {
            limit: 50,
            ..rd_db::AuditQuery::default()
        })
        .await
        .expect("audit")
        .into_iter()
        .filter(|record| record.action == rd_core::AuditAction::UpdateInstallStarted)
        .count();
    assert_eq!(refused, 4, "every refused attempt is on record");
}

#[tokio::test]
async fn nothing_is_asked_of_a_helper_that_would_not_run_it() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (harness, session) = container(directory.path()).await;
    let ask = json!({ "password": PASSWORD });
    let (code, body) = post_json_with_cookie(&harness.router, REQUEST, &session, ask.clone()).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "update.helper_silent", "{body}");
    for (word, expected) in [
        ("setup", "update.helper_setup"),
        ("busy", "update.helper_busy"),
        ("quiet_time", "update.helper_quiet_time"),
        ("rate_limit", "update.helper_rate_limit"),
    ] {
        helper_says(directory.path(), word);
        let (code, body) =
            post_json_with_cookie(&harness.router, REQUEST, &session, ask.clone()).await;
        assert_eq!(code, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], expected, "{body}");
    }
    std::fs::remove_dir(directory.path().join("update/request")).expect("remove");
    let (code, body) = post_json_with_cookie(&harness.router, REQUEST, &session, ask).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "update.helper_missing", "{body}");
    let body = status(&harness, &session).await;
    assert!(
        body["helper"].is_null() && body["install"].is_null(),
        "{body}"
    );
    assert_eq!(note(directory.path()), None);
}
