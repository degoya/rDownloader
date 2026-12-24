//! RD-1650-30: what an automatic subscription remembers of its cleared history binds its own
//! checks alone; a link a person adds by hand goes its ordinary way.

use axum::http::StatusCode;
use serde_json::json;

use super::{body, common, delete_json, get_json, post_json};

#[tokio::test]
async fn a_cleared_item_added_by_hand_enters_the_linkgrabber() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let mut request = body("Automatic");
    request["mode"] = json!("auto_queue");
    let (status, created) = post_json(&harness.router, "/api/v1/subscriptions", request).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id: rd_core::SubscriptionId = created["id"]
        .as_str()
        .expect("id")
        .parse()
        .expect("subscription id");
    let url = "https://cleared.test/loaded.rar";
    let item = || rd_db::NewSubscriptionItem {
        item_key: format!("url:{url}"),
        title: "Loaded".to_owned(),
        url: url.parse().expect("url"),
        published_at: None,
        duration_seconds: None,
        state: rd_core::SubscriptionItemState::Queued,
        reason: None,
        source_category: None,
        media_type: None,
        attributes: std::collections::BTreeMap::new(),
        password: None,
    };
    harness
        .database
        .record_subscription_items(id, vec![item()])
        .await
        .expect("item");
    let (status, removed) = delete_json(
        &harness.router,
        &format!("/api/v1/subscriptions/{id}/history"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{removed}");
    assert_eq!(removed["deleted_items"], 1);
    let again = harness
        .database
        .record_subscription_items(id, vec![item()])
        .await
        .expect("poll");
    assert!(again.is_empty(), "the next check does not bring it back");

    let (status, answer) = post_json(
        &harness.router,
        "/api/v1/collector/batches",
        json!({
            "text": url,
            "source": "manual",
            "source_label": null,
            "package_name": null,
            "password": null
        }),
    )
    .await;
    assert!(status.is_success(), "{answer}");
    let (_, candidates) = get_json(&harness.router, "/api/v1/collector/candidates").await;
    assert!(
        candidates.to_string().contains(url),
        "the link is there: {candidates}"
    );
}
