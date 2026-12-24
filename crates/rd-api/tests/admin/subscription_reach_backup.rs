//! RD-1660-04: whether a subscription's entries may point into the own network travels with the
//! settings and with the subscriptions' own export. A file written before there was a choice
//! holds subscriptions that were allowed to, so they come back allowed.

use crate::common;

use axum::{Router, http::StatusCode};
use common::{get_json, post_json, post_json_strict, test_harness, test_router};
use serde_json::{Value, json};

/// The stored value of every subscription, by name.
async fn stored(router: &Router) -> Value {
    let (status, listed) = get_json(router, "/api/v1/subscriptions").await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    listed
        .as_array()
        .expect("array")
        .iter()
        .map(|subscription| {
            (
                subscription["name"].as_str().expect("name").to_owned(),
                subscription["allow_local_network"].clone(),
            )
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// Two subscriptions, each with the value its address would not give it.
async fn seeded(router: &Router) {
    for (name, url, allowed) in [
        ("Allowed", "http://203.0.113.9/feed.xml", true),
        ("Internet only", "http://192.168.1.10/feed.xml", false),
    ] {
        let (status, created) = post_json(
            router,
            "/api/v1/subscriptions",
            json!({
                "name": name, "url": url, "kind": "feed", "enabled": false,
                "interval_seconds": 3_600, "allow_local_network": allowed
            }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
    }
}

/// The bundle as a version without the choice wrote it.
fn older(mut bundle: Value) -> Value {
    for subscription in bundle["subscriptions"].as_array_mut().expect("array") {
        let entry = subscription.as_object_mut().expect("object");
        assert!(entry.remove("allow_local_network").is_some(), "{entry:?}");
    }
    bundle
}

#[tokio::test]
async fn the_subscriptions_export_carries_the_permission_and_an_older_one_allows() {
    let source_dir = tempfile::tempdir().expect("tempdir");
    let source = test_router(source_dir.path()).await;
    seeded(&source).await;
    let (status, bundle) = get_json(&source, "/api/v1/subscriptions/export").await;
    assert_eq!(status, StatusCode::OK, "{bundle}");
    for (bundle, expected) in [
        (
            bundle.clone(),
            json!({ "Allowed": true, "Internet only": false }),
        ),
        (
            older(bundle),
            json!({ "Allowed": true, "Internet only": true }),
        ),
    ] {
        let target_dir = tempfile::tempdir().expect("tempdir");
        let target = test_router(target_dir.path()).await;
        let (status, summary) = post_json(&target, "/api/v1/subscriptions/import", bundle).await;
        assert_eq!(status, StatusCode::OK, "{summary}");
        assert_eq!(summary["created"], 2, "{summary}");
        assert_eq!(stored(&target).await, expected);
    }
}

#[tokio::test]
async fn the_settings_backup_carries_the_permission_and_an_older_one_allows() {
    let source_dir = tempfile::tempdir().expect("tempdir");
    let source = test_router(source_dir.path()).await;
    seeded(&source).await;
    let (status, bundle) = post_json_strict(
        &source,
        "/api/v1/settings/export",
        json!({ "include_secrets": false, "passphrase": null }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{bundle}");
    for (bundle, expected) in [
        (
            bundle.clone(),
            json!({ "Allowed": true, "Internet only": false }),
        ),
        (
            older(bundle),
            json!({ "Allowed": true, "Internet only": true }),
        ),
    ] {
        let target_dir = tempfile::tempdir().expect("tempdir");
        let target = test_harness(target_dir.path()).await;
        let (status, answer) = post_json_strict(
            &target.router,
            "/api/v1/settings/import",
            json!({ "bundle": bundle, "passphrase": null }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        // The restore replaced the sign-in the test's requests carry, so this reads the rows.
        let rows = target.database.list_subscriptions().await.expect("rows");
        let restored: serde_json::Map<_, _> = rows
            .into_iter()
            .map(|row| (row.name, row.allow_local_network.into()))
            .collect();
        assert_eq!(Value::from(restored), expected);
    }
}
