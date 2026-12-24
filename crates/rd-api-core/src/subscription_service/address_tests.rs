//! Where an entry the poll queues by itself may point (RD-1660-04), for every kind of
//! subscription and every place its own address can be at. Allowed into the own network, a link
//! to this machine or into the home network goes on as a pasted one does; not allowed, none of
//! them is asked for.
//!
//! The reviewed item's way is held by `rd-api`'s `intake/address_rule.rs`.

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    time::Duration,
};

use rd_core::{SignedDuration, SubscriptionItemState, SubscriptionKind, Timestamp};
use rd_subscription::{DiscoveredItem, PollOutcome, SourceAdapter};

use super::{SubscriptionService, indexer_poll_tests::indexer, tests::service_with};

const KINDS: [SubscriptionKind; 7] = [
    SubscriptionKind::Media,
    SubscriptionKind::Gallery,
    SubscriptionKind::Feed,
    SubscriptionKind::Indexer,
    SubscriptionKind::SiteRule,
    SubscriptionKind::Script,
    SubscriptionKind::GitRelease,
];

/// A unique local address no route leads to: standing in for a machine at home.
const HOME: &str = "http://[fd00:6600::10]:8080";

/// A source whose one entry is `<entries at>/<subscription's name>.bin`.
struct Source {
    kind: SubscriptionKind,
    entries_at: String,
}

#[async_trait::async_trait]
impl SourceAdapter for Source {
    fn kind(&self) -> SubscriptionKind {
        self.kind
    }

    async fn poll(&self, subscription: &rd_core::Subscription) -> anyhow::Result<PollOutcome> {
        let mut item = DiscoveredItem::new(
            subscription.name.clone(),
            format!("{}/{}.bin", self.entries_at, subscription.name).parse()?,
        );
        item.published_at = Some(start());
        Ok(PollOutcome {
            items: vec![item],
            ..PollOutcome::default()
        })
    }
}

fn start() -> Timestamp {
    Timestamp::from_ymd_hms(2030, 1, 15, 12, 0, 0).expect("time")
}

/// The addresses a subscription of `kind` is created with, each under the subscription's name.
/// One host per subscription, because polls of one host keep a distance.
fn subscribed(kind: SubscriptionKind, number: usize) -> Vec<(String, String)> {
    if kind == SubscriptionKind::Script {
        // A script has no address: its name stands there.
        return vec![("script".to_owned(), "script:links.sh".to_owned())];
    }
    [
        ("public", format!("https://source-{number}.example/list")),
        ("home", format!("http://192.168.1.{}/list", number + 10)),
        ("machine", format!("http://127.0.0.{}/list", number + 10)),
    ]
    .into_iter()
    .map(|(place, url)| (format!("{place}-{number}"), url))
    .collect()
}

struct Polled {
    service: SubscriptionService,
    database: rd_db::Database,
    /// The entries' addresses.
    entries: BTreeSet<String>,
    _directory: tempfile::TempDir,
}

/// Polls every kind from every place once, queueing by itself, with the entries at `entries_at`
/// and allowed into the own network or not.
async fn polled(entries_at: &str, allowed: bool) -> Polled {
    let directory = tempfile::tempdir().expect("tempdir");
    let adapters = KINDS
        .into_iter()
        .map(|kind| {
            Arc::new(Source {
                kind,
                entries_at: entries_at.to_owned(),
            }) as Arc<dyn SourceAdapter>
        })
        .collect();
    let (service, database) =
        service_with(directory.path(), adapters, Arc::new(Mutex::new(start()))).await;
    let mut entries = BTreeSet::new();
    for (number, kind) in KINDS.into_iter().enumerate() {
        for (name, url) in subscribed(kind, number) {
            entries.insert(format!("{entries_at}/{name}.bin"));
            let created = database
                .create_subscription(rd_db::NewSubscription {
                    name: name.clone(),
                    url: url.parse().expect("url"),
                    kind,
                    // The test polls; the service's own cycle leaves these alone.
                    enabled: false,
                    mode: rd_core::SubscriptionMode::AutoQueue,
                    allow_local_network: allowed,
                    backlog: rd_core::BacklogPolicy::Since(start() - SignedDuration::from_hours(1)),
                    ..indexer()
                })
                .await
                .expect("subscription");
            service.poll_now(created.id).await.expect("poll");
            let items = database
                .subscription_item_page(created.id, None, 10, 0)
                .await
                .expect("items")
                .items;
            let states: Vec<_> = items.iter().map(|item| item.state).collect();
            assert_eq!(states, [SubscriptionItemState::Queued], "{kind:?} {name}");
        }
    }
    Polled {
        service,
        database,
        entries,
        _directory: directory,
    }
}

impl Polled {
    /// Every entry is in the LinkGrabber. None is held to an address rule when its subscription is
    /// `allowed`, else each is held to the internet.
    async fn all_taken(&self, allowed: bool) {
        let taken: BTreeSet<String> = self
            .database
            .list_candidates()
            .await
            .expect("candidates")
            .into_iter()
            .map(|candidate| candidate.url.to_string())
            .collect();
        assert_eq!(taken, self.entries);
        let held = self
            .database
            .candidates_remote_reach()
            .await
            .expect("reaches");
        if allowed {
            assert!(held.is_empty(), "{held:?}");
        } else {
            assert_eq!(held.len(), self.entries.len(), "{held:?}");
            assert!(
                held.values().all(|local_network| !local_network),
                "{held:?}"
            );
        }
    }

    /// Waits until every entry was refused by the check, and says so with its reason.
    async fn all_refused(&self) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            let codes: Vec<_> = self
                .database
                .list_candidates()
                .await
                .expect("candidates")
                .into_iter()
                .map(|candidate| candidate.error_code)
                .collect();
            if codes.len() == self.entries.len()
                && codes.iter().all(|code| {
                    code.as_deref() == Some(crate::link_check_service::CODE_CHECK_INTERNAL_ADDRESS)
                })
            {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "not every entry was refused: {codes:?}"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
}

#[tokio::test]
async fn an_entry_in_the_home_network_is_queued_by_every_kind() {
    let polled = polled(HOME, true).await;
    polled.all_taken(true).await;
    polled.service.shutdown();
}

#[tokio::test]
async fn an_entry_on_this_machine_is_queued_and_checked_for_every_kind() {
    let requested = Arc::new(Mutex::new(BTreeSet::new()));
    let seen = Arc::clone(&requested);
    let server = rd_testkit::serve(axum::Router::new().fallback(
        move |uri: axum::http::Uri| async move {
            rd_testkit::lock(&seen).insert(uri.path().to_owned());
            "file"
        },
    ))
    .await;
    let polled = polled(&server.url(""), true).await;
    polled.all_taken(true).await;

    let wanted: BTreeSet<String> = polled
        .entries
        .iter()
        .map(|entry| entry.replace(&server.url(""), ""))
        .collect();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while *rd_testkit::lock(&requested) != wanted {
        assert!(
            tokio::time::Instant::now() < deadline,
            "not every entry was checked: {:?}",
            rd_testkit::lock(&requested)
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    polled.service.shutdown();
}

#[tokio::test]
async fn an_entry_that_may_not_reach_home_or_this_machine_is_refused_for_every_kind() {
    let requested = Arc::new(Mutex::new(0_usize));
    let seen = Arc::clone(&requested);
    let server = rd_testkit::serve(axum::Router::new().fallback(move || async move {
        *rd_testkit::lock(&seen) += 1;
        "file"
    }))
    .await;
    for entries_at in [HOME.to_owned(), server.url("")] {
        let polled = polled(&entries_at, false).await;
        polled.all_taken(false).await;
        polled.all_refused().await;
        polled.service.shutdown();
    }
    assert_eq!(*rd_testkit::lock(&requested), 0);
}
