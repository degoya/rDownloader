//! A source that lists more than one poll takes (RD-1620-16): the entries behind the bound arrive
//! with the polls after it, and the past stays the past.

use std::sync::{Arc, Mutex};

use rd_core::{SignedDuration, SubscriptionItemState, SubscriptionKind, Timestamp};
use rd_subscription::{DiscoveredItem, PollOutcome, SourceAdapter};

use super::{SubscriptionService, tests::service_with};

const CAP: usize = rd_core::MAX_ITEMS_PER_POLL;

/// A feed whose entries the test sets, each numbered and published an hour after the one before.
#[derive(Default)]
struct ListedFeed {
    numbers: Mutex<Vec<usize>>,
}

/// The validator of a document that lists `entries`.
fn etag(entries: usize) -> String {
    format!("\"{entries}\"")
}

fn start() -> Timestamp {
    Timestamp::from_ymd_hms(2030, 1, 15, 12, 0, 0).expect("time")
}

#[async_trait::async_trait]
impl SourceAdapter for ListedFeed {
    fn kind(&self) -> SubscriptionKind {
        SubscriptionKind::Feed
    }

    async fn poll(&self, _subscription: &rd_core::Subscription) -> anyhow::Result<PollOutcome> {
        let items = self
            .numbers
            .lock()
            .expect("numbers")
            .iter()
            .map(|number| -> anyhow::Result<DiscoveredItem> {
                let mut item = DiscoveredItem::new(
                    format!("Entry.{number}"),
                    format!("https://feed.test/get/{number}.rar").parse()?,
                );
                item.source_id = Some(format!("id-{number}"));
                item.published_at =
                    Some(start() - SignedDuration::from_hours(5_000 - i64::try_from(*number)?));
                Ok(item)
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        Ok(PollOutcome {
            etag: Some(etag(items.len())),
            items,
            ..PollOutcome::default()
        })
    }
}

pub(super) struct Fixture {
    pub(super) service: SubscriptionService,
    pub(super) database: rd_db::Database,
    feed: Arc<ListedFeed>,
    pub(super) id: rd_core::SubscriptionId,
    _directory: tempfile::TempDir,
}

async fn fixture(backlog: rd_core::BacklogPolicy) -> Fixture {
    fixture_in(rd_core::SubscriptionMode::Review, backlog).await
}

pub(super) async fn fixture_in(
    mode: rd_core::SubscriptionMode,
    backlog: rd_core::BacklogPolicy,
) -> Fixture {
    let directory = tempfile::tempdir().expect("tempdir");
    let feed = Arc::new(ListedFeed::default());
    let adapters: Vec<Arc<dyn SourceAdapter>> = vec![feed.clone()];
    let (service, database) =
        service_with(directory.path(), adapters, Arc::new(Mutex::new(start()))).await;
    let created = database
        .create_subscription(rd_db::NewSubscription {
            name: "Long feed".to_owned(),
            url: "https://feed.test/rss".parse().expect("url"),
            kind: SubscriptionKind::Feed,
            enabled: true,
            mode,
            category_id: None,
            priority: None,
            interval_seconds: 3_600,
            filters: rd_core::SubscriptionFilters::default(),
            backlog,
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
        })
        .await
        .expect("subscription");
    Fixture {
        service,
        database,
        feed,
        id: created.id,
        _directory: directory,
    }
}

impl Fixture {
    /// Polls a feed that lists `numbers` and answers what the run accepted and skipped.
    pub(super) async fn poll(&self, numbers: impl Iterator<Item = usize>) -> (u32, u32) {
        *self.feed.numbers.lock().expect("numbers") = numbers.collect();
        self.service.poll_now(self.id).await.expect("poll");
        let stored = self.stored().await;
        assert_eq!(stored.last_error, None);
        let runs = self
            .database
            .subscription_runs(self.id, 100)
            .await
            .expect("runs");
        // The test's clock stands still, so the newest run is told by its totals.
        let (accepted, skipped) = runs.iter().fold((0, 0), |(accepted, skipped), run| {
            (accepted + run.accepted, skipped + run.skipped)
        });
        (accepted, skipped)
    }

    async fn stored(&self) -> rd_core::Subscription {
        self.database
            .subscription(self.id)
            .await
            .expect("get")
            .expect("exists")
    }

    pub(super) async fn pending(&self) -> u64 {
        self.database
            .subscription_item_page(self.id, Some(SubscriptionItemState::Pending), 1, 0)
            .await
            .expect("items")
            .total
    }
}

/// Oldest first, so what is new stands behind the entries every poll sees again.
#[tokio::test]
async fn a_new_entry_behind_the_bound_arrives() {
    let fixture = fixture(rd_core::BacklogPolicy::FromNow).await;
    let past = CAP + 100;
    assert_eq!(
        fixture.poll(0..past).await,
        (0, u32::try_from(past).expect("count")),
        "the first poll takes the whole past as the past"
    );

    assert_eq!(fixture.poll(0..past + 3).await.0, 3);
    assert_eq!(fixture.pending().await, 3);
    fixture.service.shutdown();
}

/// More news than one poll takes: the rest comes with the next, although the document is the same.
#[tokio::test]
async fn what_one_poll_leaves_the_next_one_takes() {
    let fixture = fixture(rd_core::BacklogPolicy::FromNow).await;
    fixture.poll(0..1).await;
    assert_eq!(fixture.stored().await.etag, Some(etag(1)));

    let listed = || (0..CAP + 51).rev();
    assert_eq!(
        fixture.poll(listed()).await.0,
        u32::try_from(CAP).expect("count")
    );
    assert_eq!(
        fixture.stored().await.etag,
        Some(etag(1)),
        "with the validator stored the source answers 304 and the rest never comes"
    );
    assert_eq!(
        fixture.poll(listed()).await.0,
        u32::try_from(CAP + 50).expect("count")
    );
    assert_eq!(fixture.stored().await.etag, Some(etag(CAP + 51)));
    fixture.service.shutdown();
}

/// An older version archived the newest entries of a long feed and left the rest out. They are
/// that feed's history and not news, however late the archive meets them.
#[tokio::test]
async fn history_an_earlier_poll_cut_off_stays_history() {
    let fixture = fixture(rd_core::BacklogPolicy::FromNow).await;
    fixture.poll((100..CAP + 100).rev()).await;

    let (accepted, skipped) = fixture.poll((0..CAP + 100).rev()).await;

    assert_eq!(accepted, 0);
    assert_eq!(skipped, u32::try_from(CAP + 100).expect("count"));
    fixture.service.shutdown();
}

/// The whole backlog was asked for, so the whole backlog is there to review.
#[tokio::test]
async fn a_review_of_the_backlog_holds_all_of_it() {
    let fixture = fixture(rd_core::BacklogPolicy::ReviewAll).await;
    let past = CAP + 100;

    fixture.poll((0..past).rev()).await;

    assert_eq!(fixture.pending().await, u64::try_from(past).expect("count"));
    fixture.service.shutdown();
}
