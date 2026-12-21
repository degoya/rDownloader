//! RD-1150-04: a subscription item is queued again, whatever was decided about it before.
//!
//! The way back is the first queueing's way: the subscription's category, the LinkGrabber, the
//! item `queued` and an audit record. What it must not do is double a link silently or hand over
//! an item that has nothing to fetch.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{body, common, get_json, post_json, script_category};

/// An indexer-like item of `state` at `url`.
fn item(key: &str, url: &str, state: rd_core::SubscriptionItemState) -> rd_db::NewSubscriptionItem {
    rd_db::NewSubscriptionItem {
        item_key: key.to_owned(),
        title: format!("Some.Release.{key}"),
        url: url.parse().expect("url"),
        published_at: None,
        duration_seconds: None,
        state,
        reason: None,
        source_category: None,
        media_type: None,
        attributes: std::collections::BTreeMap::new(),
        password: None,
    }
}

/// A subscription filing into its own category, with `items` stored as a poll would store them.
async fn seeded(
    harness: &common::Harness,
    directory: &std::path::Path,
    items: Vec<rd_db::NewSubscriptionItem>,
) -> (String, String) {
    let category = script_category(&harness.router, directory).await;
    let mut request = body("Requeue source");
    request["category_id"] = json!(category);
    let (status, created) = post_json(&harness.router, "/api/v1/subscriptions", request).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    harness
        .database
        .record_subscription_items(id.parse().expect("subscription id"), items)
        .await
        .expect("items");
    (id, category)
}

/// The id of the stored item `key`, and its state.
async fn stored(router: &axum::Router, id: &str, key: &str) -> (String, String) {
    let (_, page) = get_json(
        router,
        &format!("/api/v1/subscriptions/{id}/items/page?state=all&limit=200"),
    )
    .await;
    let row = page["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|row| row["item_key"] == key)
        .unwrap_or_else(|| panic!("{key} is not stored: {page}"))
        .clone();
    (
        row["id"].as_str().expect("item id").to_owned(),
        row["state"].as_str().expect("state").to_owned(),
    )
}

async fn requeue(router: &axum::Router, id: &str, request: Value) -> Value {
    let (status, answer) = post_json(
        router,
        &format!("/api/v1/subscriptions/{id}/items/requeue"),
        request,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

/// The LinkGrabber's candidates at `url`, with their states and package categories.
async fn candidates_at(harness: &common::Harness, url: &str) -> Vec<(String, Option<String>)> {
    let packages = harness
        .database
        .list_collector_packages()
        .await
        .expect("packages");
    harness
        .database
        .list_candidates()
        .await
        .expect("candidates")
        .into_iter()
        .filter(|candidate| candidate.url.as_str() == url)
        .map(|candidate| {
            let category = packages
                .iter()
                .find(|package| Some(package.id) == candidate.package_id)
                .and_then(|package| package.category_id)
                .map(|category| category.to_string());
            (
                serde_json::to_value(candidate.state)
                    .expect("state")
                    .as_str()
                    .expect("state word")
                    .to_owned(),
                category,
            )
        })
        .collect()
}

#[tokio::test]
async fn a_dismissed_item_goes_back_to_the_linkgrabber_in_its_category_and_is_audited() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let url = "https://requeue.test/dismissed.nzb";
    let (id, category) = seeded(
        &harness,
        directory.path(),
        vec![item(
            "dismissed",
            url,
            rd_core::SubscriptionItemState::Dismissed,
        )],
    )
    .await;
    let (item_id, _) = stored(&harness.router, &id, "dismissed").await;

    let answer = requeue(&harness.router, &id, json!({ "item_ids": [item_id] })).await;
    assert_eq!(answer, json!({ "requeued": [item_id], "refused": [] }));
    assert_eq!(stored(&harness.router, &id, "dismissed").await.1, "queued");
    let candidates = candidates_at(&harness, url).await;
    assert_eq!(candidates.len(), 1, "{candidates:?}");
    assert_eq!(candidates[0].1.as_deref(), Some(category.as_str()));

    let (status, records) = get_json(
        &harness.router,
        "/api/v1/audit/records?action=subscription_item_requeued&limit=50",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{records}");
    let rows = records["records"].as_array().expect("records");
    assert_eq!(rows.len(), 1, "{records}");
    assert_eq!(rows[0]["target_id"], item_id.as_str());
    assert_eq!(rows[0]["details"]["previous_state"], "dismissed");
    assert_eq!(rows[0]["details"]["duplicate"], "false");
}

/// A queued item whose download is gone -- finished and cleared, or deleted -- has nothing left
/// in the LinkGrabber or the list, so it is queued again like a new one.
#[tokio::test]
async fn a_queued_item_whose_download_is_gone_is_queued_again() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let url = "https://requeue.test/finished.nzb";
    let (id, _) = seeded(
        &harness,
        directory.path(),
        vec![item(
            "finished",
            url,
            rd_core::SubscriptionItemState::Queued,
        )],
    )
    .await;
    let (item_id, _) = stored(&harness.router, &id, "finished").await;

    let answer = requeue(&harness.router, &id, json!({ "item_ids": [item_id] })).await;
    assert_eq!(answer["requeued"], json!([item_id]), "{answer}");
    assert_eq!(candidates_at(&harness, url).await.len(), 1);
}

/// The second time the address is still in the LinkGrabber: refused with a code, not doubled --
/// and queued anyway when the caller says so, marked as the duplicate it is.
#[tokio::test]
async fn an_address_still_in_the_linkgrabber_is_refused_unless_duplicates_are_allowed() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let url = "https://requeue.test/twice.nzb";
    let (id, _) = seeded(
        &harness,
        directory.path(),
        vec![item("twice", url, rd_core::SubscriptionItemState::Skipped)],
    )
    .await;
    let (item_id, _) = stored(&harness.router, &id, "twice").await;
    requeue(&harness.router, &id, json!({ "item_ids": [item_id] })).await;

    let answer = requeue(&harness.router, &id, json!({ "item_ids": [item_id] })).await;
    assert_eq!(answer["requeued"], json!([]), "{answer}");
    assert_eq!(answer["refused"][0]["item_id"], item_id.as_str());
    assert_eq!(answer["refused"][0]["code"], "subscription.item_duplicate");
    assert_eq!(candidates_at(&harness, url).await.len(), 1);

    let answer = requeue(
        &harness.router,
        &id,
        json!({ "item_ids": [item_id], "allow_duplicate": true }),
    )
    .await;
    assert_eq!(answer["requeued"], json!([item_id]), "{answer}");
    // The new link is stored as a duplicate, claimed for its online check (`checking`) and
    // given the mark back when the check is recorded. "No candidate is checking" is therefore
    // true before the claim as well as after the check; only `checked_at` says the check is
    // over and the mark survived it (RD-1580-03).
    common::eventually(
        common::WAIT,
        "the checks at the address never finished",
        || async {
            let candidates = harness
                .database
                .list_candidates()
                .await
                .expect("candidates");
            candidates
                .iter()
                .filter(|candidate| candidate.url.as_str() == url)
                .all(|candidate| candidate.checked_at.is_some())
                .then_some(())
        },
    )
    .await;
    let states: Vec<String> = candidates_at(&harness, url)
        .await
        .into_iter()
        .map(|(state, _)| state)
        .collect();
    assert_eq!(states.len(), 2, "{states:?}");
    assert!(
        states.iter().any(|state| state == "duplicate"),
        "{states:?}"
    );
}

/// Nothing to fetch, or not this subscription's: refused per item with a code, the state kept,
/// and the rest of the request still done.
#[tokio::test]
async fn an_item_without_a_source_or_of_another_subscription_is_refused_with_a_code() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let (id, _) = seeded(
        &harness,
        directory.path(),
        vec![
            item(
                "nothing",
                "urn:release:nothing",
                rd_core::SubscriptionItemState::Dismissed,
            ),
            item(
                "fine",
                "https://requeue.test/fine.nzb",
                rd_core::SubscriptionItemState::Dismissed,
            ),
        ],
    )
    .await;
    let (nothing, _) = stored(&harness.router, &id, "nothing").await;
    let (fine, _) = stored(&harness.router, &id, "fine").await;
    let (status, other) = post_json(&harness.router, "/api/v1/subscriptions", body("Other")).await;
    assert_eq!(status, StatusCode::CREATED, "{other}");
    let other = other["id"].as_str().expect("id");

    let answer = requeue(&harness.router, &id, json!({ "item_ids": [nothing, fine] })).await;
    assert_eq!(answer["requeued"], json!([fine]), "{answer}");
    assert_eq!(answer["refused"][0]["code"], "subscription.item_no_source");
    assert_eq!(stored(&harness.router, &id, "nothing").await.1, "dismissed");

    let answer = requeue(&harness.router, other, json!({ "item_ids": [fine] })).await;
    assert_eq!(answer["refused"][0]["code"], "subscription.item_not_found");

    let (status, refused) = post_json(
        &harness.router,
        &format!("/api/v1/subscriptions/{id}/items/requeue"),
        json!({ "item_ids": [] }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["code"], "request.bulk_range");
}

/// A second category beside `script_category`'s, on the same storage root.
async fn second_category(router: &axum::Router) -> String {
    let (_, roots) = get_json(router, "/api/v1/storage-roots").await;
    let root = roots.as_array().expect("roots")[0]["id"].clone();
    let (status, created) = post_json(
        router,
        "/api/v1/categories",
        json!({
            "name": "Movies", "color": "#F472B6", "storage_root_id": root,
            "relative_path": "movies", "is_default": false
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    created["id"].as_str().expect("category id").to_owned()
}

async fn default_priority(router: &axum::Router, category: &str, priority: &str) {
    let (status, stored) = super::put_json(
        router,
        &format!("/api/v1/categories/{category}/default-priority"),
        json!({ "default_priority": priority }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{stored}");
}

/// A subscription in one category with `priority` (`None`: not set) files one package through
/// a requeued item; it is enqueued and moved into a second category. Answers the LinkGrabber
/// package's priority and whether it was chosen, then the queued package's priority before and
/// after the move. The categories default to `first` and `second`.
async fn priority_through_a_category_change(
    priority: Option<&str>,
    first: &str,
    second: &str,
) -> (rd_core::DownloadPriority, bool, Value, Value) {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let url = "https://requeue.test/priority/episode.mkv";
    let category = script_category(&harness.router, directory.path()).await;
    let other = second_category(&harness.router).await;
    default_priority(&harness.router, &category, first).await;
    default_priority(&harness.router, &other, second).await;
    let mut request = body("Priority source");
    request["category_id"] = json!(category);
    if let Some(priority) = priority {
        request["priority"] = json!(priority);
    }
    let (status, created) = post_json(&harness.router, "/api/v1/subscriptions", request).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["priority"], json!(priority), "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    harness
        .database
        .record_subscription_items(
            id.parse().expect("subscription id"),
            vec![item(
                "priority",
                url,
                rd_core::SubscriptionItemState::Dismissed,
            )],
        )
        .await
        .expect("items");
    let (item_id, _) = stored(&harness.router, &id, "priority").await;
    requeue(&harness.router, &id, json!({ "item_ids": [item_id] })).await;

    let packages = harness
        .database
        .list_collector_packages()
        .await
        .expect("packages");
    assert_eq!(packages.len(), 1, "{packages:?}");
    let (collected, chosen) = (packages[0].priority, packages[0].priority_chosen);

    // The package goes through its online check first; enqueueing waits for it.
    common::wait_for_candidates_ready(&harness.router).await;
    let (status, answer) = post_json(
        &harness.router,
        "/api/v1/collector/packages/enqueue",
        json!({ "ids": [packages[0].id.to_string()] }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let (_, queued) = get_json(&harness.router, "/api/v1/packages").await;
    let queued = queued.as_array().expect("packages")[0].clone();

    let package_id = queued["id"].as_str().expect("package id");
    let (status, moved) = post_json(
        &harness.router,
        "/api/v1/packages/bulk",
        json!({ "ids": [package_id], "category_id": other }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    let (_, after) = get_json(&harness.router, "/api/v1/packages").await;
    let after = after.as_array().expect("packages")[0].clone();
    (
        collected,
        chosen,
        queued["priority"].clone(),
        after["priority"].clone(),
    )
}

/// RD-1600-02: the subscription's own priority is the packages', as one somebody chose — so it
/// is not their category's default, neither in the LinkGrabber nor in the queue, and a category
/// change leaves it where it is (RD-1590-06). Both categories default to `low`, which an
/// inherited priority would show.
#[tokio::test]
async fn a_subscriptions_priority_is_its_packages_and_stays_through_a_category_change() {
    let (collected, chosen, queued, after) =
        priority_through_a_category_change(Some("high"), "low", "low").await;
    assert_eq!(collected, rd_core::DownloadPriority::High);
    assert!(chosen, "a subscription's priority counts as chosen");
    assert_eq!(queued, "high");
    assert_eq!(after, "high");
}

/// RD-1600-08: a subscription without a priority files packages that take their category's
/// default, not chosen, and follow the default of the category they move into — as a pasted
/// link's do (RD-1590-06).
#[tokio::test]
async fn a_subscription_without_a_priority_leaves_it_to_the_category() {
    let (_, chosen, queued, after) = priority_through_a_category_change(None, "low", "high").await;
    assert!(!chosen, "an unset priority is not a chosen one");
    assert_eq!(queued, "low", "the first category's default");
    assert_eq!(after, "high", "the second category's default");
}
