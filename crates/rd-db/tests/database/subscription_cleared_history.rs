//! What is left of a subscription's cleared history (RD-1650-30): enough to recognise what an
//! automatic subscription already had, nothing that says what it was, and not for ever.

use rd_core::{SignedDuration, SubscriptionItemState, SubscriptionMode, Timestamp};
use rd_db::{ConfigReplacement, Database, NewSubscription, NewSubscriptionItem};
use sqlx::{Connection, SqliteConnection};
use tempfile::TempDir;

use super::settings_import_children::named_subscription;

struct Fixture {
    database: Database,
    connection: SqliteConnection,
    directory: TempDir,
}

async fn fixture() -> Fixture {
    let directory = TempDir::new().expect("tempdir");
    let path = directory.path().join("cleared.sqlite");
    let database = Database::open(&path).await.expect("database");
    let mut connection = SqliteConnection::connect(&format!("sqlite://{}", path.display()))
        .await
        .expect("connect");
    sqlx::query("PRAGMA busy_timeout = 5000")
        .execute(&mut connection)
        .await
        .expect("busy timeout");
    Fixture {
        database,
        connection,
        directory,
    }
}

fn subscription(mode: SubscriptionMode) -> NewSubscription {
    NewSubscription {
        name: "Feed".to_owned(),
        url: "https://feed.test/rss".parse().expect("url"),
        kind: rd_core::SubscriptionKind::Feed,
        enabled: true,
        mode,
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
        secret_ref: None,
    }
}

fn item(key: &str, state: SubscriptionItemState) -> NewSubscriptionItem {
    NewSubscriptionItem {
        item_key: key.to_owned(),
        title: format!("Release {key}"),
        url: "https://feed.test/get/file.rar".parse().expect("url"),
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

impl Fixture {
    async fn create(&self, mode: SubscriptionMode) -> rd_core::Subscription {
        self.database
            .create_subscription(subscription(mode))
            .await
            .expect("subscription")
    }

    /// A poll that lists `keys`, answered with the ones that were new.
    async fn poll(&self, id: rd_core::SubscriptionId, keys: &[&str]) -> Vec<String> {
        let items = keys
            .iter()
            .map(|key| item(key, SubscriptionItemState::Pending))
            .collect();
        self.database
            .record_subscription_items(id, items)
            .await
            .expect("poll")
            .into_iter()
            .map(|item| item.item_key)
            .collect()
    }

    async fn clear(&self, id: rd_core::SubscriptionId) {
        self.database
            .clear_subscription_history(id)
            .await
            .expect("clear");
    }

    /// An archive with the queued items `keys`, cleared.
    async fn queued_and_cleared(&self, id: rd_core::SubscriptionId, keys: &[&str]) {
        let items = keys
            .iter()
            .map(|key| item(key, SubscriptionItemState::Queued))
            .collect();
        self.database
            .record_subscription_items(id, items)
            .await
            .expect("record");
        self.clear(id).await;
    }

    async fn remembered(&mut self) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM subscription_cleared_items")
            .fetch_one(&mut self.connection)
            .await
            .expect("count")
    }

    async fn missed_days(&mut self) -> i64 {
        sqlx::query_scalar("SELECT MAX(missed_days) FROM subscription_cleared_items")
            .fetch_one(&mut self.connection)
            .await
            .expect("missed days")
    }

    /// Lets a day pass for what is remembered.
    async fn next_day(&mut self) {
        sqlx::query("UPDATE subscription_cleared_items SET counted_at = ?")
            .bind(Timestamp::now() - SignedDuration::from_hours(25))
            .execute(&mut self.connection)
            .await
            .expect("a day later");
    }

    async fn set_missed_days(&mut self, days: i64) {
        sqlx::query("UPDATE subscription_cleared_items SET missed_days = ?")
            .bind(days)
            .execute(&mut self.connection)
            .await
            .expect("missed days");
    }
}

#[tokio::test]
async fn a_cleared_item_is_not_new_to_an_automatic_subscription() {
    let fixture = fixture().await;
    let created = fixture.create(SubscriptionMode::AutoQueue).await;
    fixture
        .database
        .record_subscription_items(
            created.id,
            vec![
                item("id:queued", SubscriptionItemState::Queued),
                item("id:dismissed", SubscriptionItemState::Dismissed),
                item("id:skipped", SubscriptionItemState::Skipped),
            ],
        )
        .await
        .expect("record");
    fixture.clear(created.id).await;

    let page = fixture
        .database
        .subscription_item_page(created.id, None, 50, 0)
        .await
        .expect("page");
    assert_eq!(page.total, 0, "the list is empty");
    let listed = ["id:queued", "id:dismissed", "id:skipped", "id:new"];
    assert_eq!(fixture.poll(created.id, &listed).await, ["id:new"]);
    for key in listed {
        assert!(
            fixture
                .database
                .subscription_knows_item(created.id, key)
                .await
                .expect("knows"),
            "{key}"
        );
    }
    // Clearing once more keeps what the first time left.
    fixture.clear(created.id).await;
    assert!(fixture.poll(created.id, &listed[..3]).await.is_empty());
}

/// The clean-up keeps an old item's key alone, and clearing takes that key as well.
#[tokio::test]
async fn an_item_the_clean_up_reduced_to_its_key_is_not_new_after_clearing_either() {
    let fixture = fixture().await;
    let created = fixture.create(SubscriptionMode::AutoQueue).await;
    fixture
        .database
        .record_subscription_items(
            created.id,
            vec![item("id:old", SubscriptionItemState::Dismissed)],
        )
        .await
        .expect("record");
    let moved = fixture
        .database
        .compact_subscription_items(Timestamp::now() + SignedDuration::from_hours(1))
        .await
        .expect("compact");
    assert_eq!(moved, 1);
    fixture.clear(created.id).await;

    assert!(fixture.poll(created.id, &["id:old"]).await.is_empty());
}

#[tokio::test]
async fn a_reviewed_subscription_offers_a_cleared_item_again() {
    let mut fixture = fixture().await;
    let created = fixture.create(SubscriptionMode::Review).await;
    fixture.queued_and_cleared(created.id, &["id:a"]).await;
    assert!(
        !fixture
            .database
            .subscription_knows_item(created.id, "id:a")
            .await
            .expect("knows")
    );

    assert_eq!(fixture.poll(created.id, &["id:a"]).await, ["id:a"]);
    // The archive holds it again, so nothing beside it has to.
    assert_eq!(fixture.remembered().await, 0);
}

/// The mode in force at the poll decides, not the one the history was cleared in.
#[tokio::test]
async fn a_subscription_made_automatic_after_clearing_does_not_load_the_past() {
    let fixture = fixture().await;
    let created = fixture.create(SubscriptionMode::Review).await;
    fixture.queued_and_cleared(created.id, &["id:a"]).await;
    fixture
        .database
        .update_subscription(created.id, subscription(SubscriptionMode::AutoQueue))
        .await
        .expect("update");

    assert_eq!(fixture.poll(created.id, &["id:a", "id:b"]).await, ["id:b"]);
}

#[tokio::test]
async fn another_subscription_does_not_inherit_what_was_cleared() {
    let fixture = fixture().await;
    let first = fixture.create(SubscriptionMode::AutoQueue).await;
    let second = fixture.create(SubscriptionMode::AutoQueue).await;
    fixture.queued_and_cleared(first.id, &["id:a"]).await;

    assert_eq!(fixture.poll(second.id, &["id:a"]).await, ["id:a"]);
}

/// A key can be the item's address, so not even the key stays readable.
#[tokio::test]
async fn nothing_that_names_the_item_stays_in_the_database() {
    let mut fixture = fixture().await;
    let created = fixture.create(SubscriptionMode::AutoQueue).await;
    fixture
        .queued_and_cleared(created.id, &["url:https://feed.test/canary-1650?key=abc"])
        .await;

    let (key_hash,): (String,) = sqlx::query_as("SELECT key_hash FROM subscription_cleared_items")
        .fetch_one(&mut fixture.connection)
        .await
        .expect("row");
    assert_eq!(key_hash.len(), 32);
    assert!(key_hash.chars().all(|digit| digit.is_ascii_hexdigit()));
}

/// Absence counts once a day and only from a list with entries; one listing takes it all back.
#[tokio::test]
async fn an_empty_or_short_list_does_not_make_it_forget() {
    let mut fixture = fixture().await;
    let created = fixture.create(SubscriptionMode::AutoQueue).await;
    fixture
        .queued_and_cleared(created.id, &["id:a", "id:b"])
        .await;

    fixture.next_day().await;
    fixture.poll(created.id, &[]).await;
    assert_eq!(fixture.missed_days().await, 0, "an empty list says nothing");

    for _ in 0..3 {
        fixture.poll(created.id, &["id:other"]).await;
    }
    assert_eq!(fixture.missed_days().await, 1, "three polls, one day");

    fixture.set_missed_days(88).await;
    fixture.next_day().await;
    fixture.poll(created.id, &["id:other"]).await;
    assert_eq!(fixture.missed_days().await, 89);
    assert_eq!(fixture.remembered().await, 2);

    fixture.next_day().await;
    assert!(fixture.poll(created.id, &["id:a", "id:b"]).await.is_empty());
    assert_eq!(fixture.missed_days().await, 0, "listed again");
}

#[tokio::test]
async fn an_item_the_source_has_not_listed_for_long_is_let_go() {
    let mut fixture = fixture().await;
    let created = fixture.create(SubscriptionMode::AutoQueue).await;
    let other = fixture.create(SubscriptionMode::AutoQueue).await;
    fixture
        .queued_and_cleared(created.id, &["id:gone", "id:listed"])
        .await;
    fixture.queued_and_cleared(other.id, &["id:gone"]).await;
    fixture.set_missed_days(89).await;
    fixture.next_day().await;

    assert!(fixture.poll(created.id, &["id:listed"]).await.is_empty());
    assert_eq!(
        fixture.remembered().await,
        2,
        "the listed one and the other subscription's stay"
    );
    assert!(fixture.poll(other.id, &["id:gone"]).await.is_empty());
    assert_eq!(fixture.poll(created.id, &["id:gone"]).await, ["id:gone"]);
}

#[tokio::test]
async fn deleting_the_subscription_forgets_what_was_cleared() {
    let mut fixture = fixture().await;
    let created = fixture.create(SubscriptionMode::AutoQueue).await;
    fixture.queued_and_cleared(created.id, &["id:a"]).await;
    assert_eq!(fixture.remembered().await, 1);

    fixture
        .database
        .delete_subscription(created.id)
        .await
        .expect("delete");
    assert_eq!(fixture.remembered().await, 0);
}

/// A settings import updates a subscription it names and removes one it does not.
#[tokio::test]
async fn a_settings_import_keeps_it_for_the_subscriptions_it_names() {
    let mut fixture = fixture().await;
    let kept = fixture.create(SubscriptionMode::AutoQueue).await;
    let dropped = fixture.create(SubscriptionMode::AutoQueue).await;
    fixture.queued_and_cleared(kept.id, &["id:a"]).await;
    fixture.queued_and_cleared(dropped.id, &["id:a"]).await;

    fixture
        .database
        .replace_config(ConfigReplacement {
            subscriptions: vec![named_subscription(&kept, "renamed")],
            ..ConfigReplacement::default()
        })
        .await
        .expect("import");

    assert_eq!(fixture.remembered().await, 1);
    assert!(fixture.poll(kept.id, &["id:a"]).await.is_empty());
}

#[tokio::test]
async fn the_full_backup_carries_it() {
    let fixture = fixture().await;
    let created = fixture.create(SubscriptionMode::AutoQueue).await;
    fixture.queued_and_cleared(created.id, &["id:a"]).await;
    let copy = fixture.directory.path().join("snapshot.sqlite3");
    fixture.database.snapshot_into(&copy).await.expect("copy");

    let restored = Database::open(&copy).await.expect("restored");
    let created = restored
        .record_subscription_items(
            created.id,
            vec![item("id:a", SubscriptionItemState::Pending)],
        )
        .await
        .expect("poll");
    assert!(created.is_empty());
}
