//! What an import does with the credentials stored here (RD-1650-19): every one the bundle
//! brings no value for is gone afterwards. The preview says so before, the answer after, both
//! in the same kinds and figures.

use axum::http::StatusCode;
use serde_json::json;

use super::{export, import, seed_all};
use crate::common::{Harness, post_json_strict, test_harness};

/// What [`seed_all`] stored: one credential of every kind but the subscription's and the
/// indexer's, which [`seed_token_holders`] adds.
fn everything() -> serde_json::Value {
    json!({
        "accounts": 1,
        "proxy_profiles": 1,
        "usenet_servers": 1,
        "auth_profiles": 1,
        "indexers": 1,
        "subscriptions": 1,
    })
}

fn nothing() -> serde_json::Value {
    json!({
        "accounts": 0,
        "proxy_profiles": 0,
        "usenet_servers": 0,
        "auth_profiles": 0,
        "indexers": 0,
        "subscriptions": 0,
    })
}

/// An indexer and an indexer subscription, each with its key.
async fn seed_token_holders(harness: &Harness) {
    let mut keys = Vec::new();
    for key in ["indexer-key", "feed-key"] {
        keys.push(
            harness
                .secrets
                .put_string(key.to_owned())
                .await
                .expect("key"),
        );
    }
    let feed_key = keys.pop();
    harness
        .database
        .create_indexer(rd_db::NewIndexer {
            name: "Indexer".to_owned(),
            url: "https://indexer.example.test/api"
                .parse()
                .expect("indexer URL"),
            secret_ref: keys.pop(),
            categories: Vec::new(),
            enabled: true,
            list_style: rd_core::IndexerListStyle::Compact,
        })
        .await
        .expect("indexer");
    harness
        .database
        .create_subscription(rd_db::NewSubscription {
            name: "Indexer feed".to_owned(),
            url: "https://indexer.example.test/api"
                .parse()
                .expect("feed URL"),
            kind: rd_core::SubscriptionKind::Indexer,
            enabled: false,
            mode: rd_core::SubscriptionMode::Review,
            category_id: None,
            priority: None,
            interval_seconds: 3_600,
            filters: rd_core::SubscriptionFilters::default(),
            backlog: rd_core::BacklogPolicy::default(),
            category_map: Vec::new(),
            source_categories: Vec::new(),
            every_release: false,
            view: rd_core::SubscriptionView::List,
            autoplay: false,
            card_ratio: rd_core::SubscriptionCardRatio::TwoOne,
            schedule: None,
            script_arguments: Vec::new(),
            indexer_search: rd_core::IndexerSearch::default(),
            git_release: rd_core::GitReleaseOptions::default(),
            allow_local_network: true,
            secret_ref: feed_key,
        })
        .await
        .expect("subscription");
}

async fn preview(harness: &Harness, bundle: &serde_json::Value) -> serde_json::Value {
    let (status, answer) = post_json_strict(
        &harness.router,
        "/api/v1/settings/import/preview",
        json!({ "bundle": bundle }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer["credentials_removed"].clone()
}

#[tokio::test]
async fn secretless_import_removes_credentials() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    let seeded = seed_all(&harness, directory.path()).await;
    let bundle = export(&harness.router, false).await;
    assert!(bundle["secrets"].is_null());
    assert!(bundle["accounts"][0]["secret_slot"].is_null());
    let (status, _) = import(&harness.router, bundle, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        harness
            .database
            .account_secret_refs(seeded.account_id)
            .await
            .expect("refs"),
        Some((None, None))
    );
    assert!(!harness.database.list_accounts().await.expect("accounts")[0].has_secret);
    for reference in seeded.old_refs {
        assert!(harness.secrets.get(&reference).await.is_err());
    }
}

#[tokio::test]
async fn an_import_names_the_credentials_it_removes_before_and_after() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    let seeded = seed_all(&harness, directory.path()).await;
    seed_token_holders(&harness).await;
    let bundle = export(&harness.router, false).await;

    assert_eq!(preview(&harness, &bundle).await, everything());
    // A preview changes nothing.
    assert!(harness.secrets.get(&seeded.old_refs[1]).await.is_ok());

    let (status, summary) = import(&harness.router, bundle, None).await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["credentials_removed"], everything());
    let subscriptions = harness.database.list_subscriptions().await;
    assert_eq!(subscriptions.expect("subscriptions")[0].secret_ref, None);
}

#[tokio::test]
async fn an_import_with_credentials_removes_only_what_the_bundle_lacks() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    seed_all(&harness, directory.path()).await;
    seed_token_holders(&harness).await;
    let mut bundle = export(&harness.router, true).await;
    assert_eq!(preview(&harness, &bundle).await, nothing());

    // One left out, and one that lost only the second of its two values.
    bundle["usenet_servers"] = json!([]);
    bundle["accounts"][0]["cookies_slot"] = serde_json::Value::Null;
    let mut expected = nothing();
    expected["usenet_servers"] = json!(1);
    expected["accounts"] = json!(1);
    assert_eq!(preview(&harness, &bundle).await, expected);
}

#[tokio::test]
async fn a_preview_refuses_what_the_import_refuses() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    let mut bundle = export(&harness.router, false).await;
    bundle["version"] = json!(999);
    let (status, error) = post_json_strict(
        &harness.router,
        "/api/v1/settings/import/preview",
        json!({ "bundle": bundle }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error["code"], "settings.backup_version_unsupported");
}
