//! The quota of a Usenet server in the settings bundle (RD-1620-16).

use crate::common;

use axum::{Router, http::StatusCode};
use common::{Harness, post_json_strict, test_harness};
use rd_core::{UsenetQuota, UsenetServerId};
use serde_json::{Value, json};

const PASSWORD: &str = "nntp-password-must-stay-out";

async fn block_account(harness: &Harness) -> UsenetServerId {
    let password = harness
        .secrets
        .put_string(PASSWORD.to_owned())
        .await
        .expect("password");
    let id = harness
        .database
        .create_usenet_server(rd_db::NewUsenetServer {
            name: "block".to_owned(),
            host: "news.example.test".to_owned(),
            port: 563,
            tls: true,
            username: Some("reader".to_owned()),
            password_ref: Some(password),
            proxy_profile_id: None,
            priority: 5,
            max_connections: 8,
            enabled: true,
        })
        .await
        .expect("server")
        .id;
    harness
        .database
        .set_usenet_quota(
            id,
            rd_db::UsenetQuotaInput {
                limit_bytes: Some(1_000),
                action: rd_core::UsenetQuotaAction::Pause,
                reset_on: None,
                reset_usage: false,
            },
        )
        .await
        .expect("quota");
    harness
        .database
        .record_usenet_traffic(vec![(id, 400)])
        .await
        .expect("traffic");
    id
}

async fn export(router: &Router) -> Value {
    let (status, bundle) = post_json_strict(
        router,
        "/api/v1/settings/export",
        json!({ "include_secrets": false, "passphrase": null }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{bundle}");
    bundle
}

async fn import(router: &Router, bundle: Value) -> (StatusCode, Value) {
    post_json_strict(
        router,
        "/api/v1/settings/import",
        json!({ "bundle": bundle, "passphrase": null }),
    )
    .await
}

async fn quota(harness: &Harness, id: UsenetServerId) -> Option<UsenetQuota> {
    harness
        .database
        .list_usenet_servers()
        .await
        .expect("servers")
        .into_iter()
        .find(|server| server.id == id)
        .expect("server")
        .quota
}

#[tokio::test]
async fn the_bundle_carries_the_quota_and_neither_its_usage_nor_the_password() {
    let directory = tempfile::tempdir().expect("tempdir");
    let source = test_harness(directory.path()).await;
    let id = block_account(&source).await;
    let bundle = export(&source.router).await;
    assert_eq!(
        bundle["usenet_servers"][0]["quota"],
        json!({ "limit_bytes": 1_000, "action": "pause", "reset_on": null })
    );
    assert!(!bundle.to_string().contains(PASSWORD));

    let other_directory = tempfile::tempdir().expect("tempdir");
    let other = test_harness(other_directory.path()).await;
    let (status, answer) = import(&other.router, bundle).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let imported = quota(&other, id).await.expect("quota");
    assert_eq!(imported.limit_bytes, 1_000);
    assert_eq!(imported.action, rd_core::UsenetQuotaAction::Pause);
    assert_eq!(imported.used_bytes, 0, "counted here, not there");
}

#[tokio::test]
async fn a_bundle_of_an_earlier_version_still_imports_and_leaves_the_quota_alone() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    let id = block_account(&harness).await;
    let mut bundle = export(&harness.router).await;
    bundle["usenet_servers"][0]
        .as_object_mut()
        .expect("server")
        .remove("quota");

    let (status, answer) = import(&harness.router, bundle).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let kept = quota(&harness, id).await.expect("quota");
    assert_eq!((kept.limit_bytes, kept.used_bytes), (1_000, 400));
}

/// An export is often older than the reset day in it; the day must not reset the figure again.
#[tokio::test]
async fn a_reset_day_gone_by_imports_without_the_day() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    let id = block_account(&harness).await;
    let mut bundle = export(&harness.router).await;
    bundle["usenet_servers"][0]["quota"]["reset_on"] = json!("2026-01-01");

    let (status, answer) = import(&harness.router, bundle).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let kept = quota(&harness, id).await.expect("quota");
    assert_eq!(kept.reset_on, None);
    assert_eq!(kept.used_bytes, 400);
}
