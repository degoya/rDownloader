//! RD-1540-01: the LinkGrabber's online check and the downloads share one set of holds on a pair
//! of an account and a hoster. A link whose first multihoster is held for its hoster is checked
//! through the second; a limit the check meets holds the pair for a download's start as well;
//! with every covering account held the link is "unknown", never "offline".
//!
//! Two stand-in multihoster resolvers take the place of installed components: both list
//! rapidgator.net in their catalogue, count the checks they are asked for, and the first one
//! answers with its limit when the test says so.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use async_trait::async_trait;
use axum::http::StatusCode;
use rd_core::{AccountId, Failure, FailureKind, LinkCandidateState, LinkStatus, Timestamp};
use rd_plugin_api::{
    AccountStatus, CheckRequest, ResolveRequest, ResolvedDownload, Resolver, ResolverMetadata,
};
use serde_json::json;
use url::Url;

use crate::common;

const LINK: &str = "https://rapidgator.net/file/0123456789abcdef/part1.rar.html";

/// A multihoster that serves rapidgator.net and counts the checks it was asked for.
struct Multihoster {
    metadata: ResolverMetadata,
    limited: bool,
    checks: Arc<AtomicUsize>,
}

impl Multihoster {
    fn resolver(slug: &str, plugin: &str, limited: bool) -> (Arc<dyn Resolver>, Arc<AtomicUsize>) {
        let checks = Arc::new(AtomicUsize::new(0));
        let resolver = Arc::new(Self {
            metadata: ResolverMetadata {
                plugin_id: plugin.parse().expect("plugin id"),
                name: slug.to_owned(),
                version: "1.0.0".to_owned(),
                provider_slug: slug.to_owned(),
                domains: Vec::new(),
                max_concurrent_downloads: 1,
                max_chunks_per_file: None,
                requires_account: true,
            },
            limited,
            checks: Arc::clone(&checks),
        });
        (resolver, checks)
    }
}

#[async_trait]
impl Resolver for Multihoster {
    fn metadata(&self) -> &ResolverMetadata {
        &self.metadata
    }

    fn matches(&self, _url: &Url) -> bool {
        false
    }

    async fn check_account(&self, _account_id: AccountId) -> Result<AccountStatus, Failure> {
        Ok(AccountStatus {
            valid: true,
            premium: true,
            label: Vec::new(),
            traffic_left: None,
            traffic_used: None,
        })
    }

    async fn resolve(&self, _request: ResolveRequest) -> Result<ResolvedDownload, Failure> {
        Err(Failure::new(FailureKind::Permanent, "not asked here"))
    }

    async fn check(&self, request: CheckRequest) -> Result<Vec<rd_core::PluginLinkCheck>, Failure> {
        self.checks.fetch_add(1, Ordering::SeqCst);
        if self.limited {
            return Err(limit_reached(&self.metadata.provider_slug));
        }
        Ok(request
            .urls
            .into_iter()
            .map(|url| rd_core::PluginLinkCheck {
                url,
                status: LinkStatus::Online,
                file_name: Some("part1.rar".to_owned()),
                size: None,
            })
            .collect())
    }

    async fn hosters(&self, _account_id: AccountId) -> Result<Vec<String>, Failure> {
        Ok(vec!["rapidgator.net".to_owned()])
    }
}

fn limit_reached(slug: &str) -> Failure {
    Failure::coded(
        FailureKind::RateLimited {
            retry_after_seconds: Some(3600),
        },
        &format!("{slug}.limit_reached"),
        "The account's limit for this hoster is reached",
    )
}

struct Setup {
    harness: common::Harness,
    first: AccountId,
    second: AccountId,
    first_checks: Arc<AtomicUsize>,
    second_checks: Arc<AtomicUsize>,
    _directory: tempfile::TempDir,
}

/// Two multihoster accounts, `firstdebrid` before `seconddebrid` in the account list.
async fn setup(first_limited: bool) -> Setup {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let (first_resolver, first_checks) = Multihoster::resolver(
        "firstdebrid",
        "019d0000-0000-7000-8000-000000154001",
        first_limited,
    );
    let (second_resolver, second_checks) = Multihoster::resolver(
        "seconddebrid",
        "019d0000-0000-7000-8000-000000154002",
        false,
    );
    harness
        .scheduler
        .resolvers()
        .install_for_tests(vec![first_resolver, second_resolver]);
    let account = |provider: &'static str| {
        let database = harness.database.clone();
        async move {
            database
                .create_account(rd_db::NewAccount {
                    provider: provider.to_owned(),
                    label: format!("{provider} account"),
                    username: None,
                    credential_mode: None,
                    secret_ref: None,
                    cookie_ref: None,
                    proxy_profile_id: None,
                    enabled: true,
                })
                .await
                .expect("account")
                .id
        }
    };
    let first = account("firstdebrid").await;
    let second = account("seconddebrid").await;
    Setup {
        harness,
        first,
        second,
        first_checks,
        second_checks,
        _directory: directory,
    }
}

/// Pastes [`LINK`] into the LinkGrabber and waits for its recorded check.
async fn checked(harness: &common::Harness) -> rd_core::LinkCandidate {
    let (status, body) = common::post_json(
        &harness.router,
        "/api/v1/collector/batches",
        json!({ "text": LINK, "source": "manual" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let link: Url = LINK.parse().expect("URL");
    let database = &harness.database;
    common::eventually(common::WAIT, "the link was never checked", || {
        let link = link.clone();
        async move {
            database
                .list_candidates()
                .await
                .expect("candidates")
                .into_iter()
                .find(|candidate| candidate.url == link)
                .filter(|candidate| {
                    candidate.checked_at.is_some()
                        && candidate.state != LinkCandidateState::Checking
                })
        }
    })
    .await
}

#[tokio::test]
async fn a_link_whose_first_account_a_download_held_is_checked_through_the_second() {
    let setup = setup(false).await;
    let link: Url = LINK.parse().expect("URL");
    // What a download's start met on the first account.
    setup.harness.scheduler.hold_account_host(
        setup.first,
        &link,
        &limit_reached("firstdebrid"),
        Timestamp::now(),
    );

    let found = checked(&setup.harness).await;

    assert_eq!(found.state, LinkCandidateState::Online, "{found:?}");
    assert_eq!(
        setup.first_checks.load(Ordering::SeqCst),
        0,
        "the held account is not asked"
    );
    assert_eq!(
        setup.second_checks.load(Ordering::SeqCst),
        1,
        "checked by the second account"
    );
}

#[tokio::test]
async fn a_limit_the_check_met_holds_the_start_of_a_download_on_that_account() {
    let setup = setup(true).await;
    let link: Url = LINK.parse().expect("URL");

    let found = checked(&setup.harness).await;

    assert_eq!(found.state, LinkCandidateState::Online, "{found:?}");
    assert_eq!(setup.first_checks.load(Ordering::SeqCst), 1);
    assert_eq!(
        setup.second_checks.load(Ordering::SeqCst),
        1,
        "handed on to the second account"
    );
    let now = Timestamp::now();
    let scheduler = &setup.harness.scheduler;
    assert!(
        scheduler
            .account_held_until(setup.first, &link, now)
            .is_some(),
        "the check's limit holds the pair for the downloads"
    );
    let accounts = setup
        .harness
        .database
        .list_accounts()
        .await
        .expect("accounts");
    let candidates = scheduler.covering_accounts(&accounts, None, &link);
    assert_eq!(
        scheduler.pick_account(&candidates, &link, now),
        rd_scheduler::AccountPick::Account(setup.second),
        "a download of the link starts on the second account"
    );
}

#[tokio::test]
async fn with_every_account_held_the_link_is_unknown_not_offline() {
    let setup = setup(false).await;
    let link: Url = LINK.parse().expect("URL");
    let now = Timestamp::now();
    for (account, slug) in [(setup.first, "firstdebrid"), (setup.second, "seconddebrid")] {
        setup
            .harness
            .scheduler
            .hold_account_host(account, &link, &limit_reached(slug), now);
    }

    let found = checked(&setup.harness).await;

    assert_ne!(found.state, LinkCandidateState::Offline, "{found:?}");
    assert_eq!(
        found.error_code.as_deref(),
        Some("collector.check_accounts_held"),
        "{found:?}"
    );
    assert_eq!(
        setup.first_checks.load(Ordering::SeqCst) + setup.second_checks.load(Ordering::SeqCst),
        0,
        "no held account is asked"
    );
}

/// The download side of the same holds: a queued file every covering account is held for waits,
/// and the rates route says for which hoster and until when.
#[tokio::test]
async fn with_every_account_held_a_queued_file_waits_and_the_rates_say_why() {
    let setup = setup(false).await;
    let link: Url = LINK.parse().expect("URL");
    let now = Timestamp::now();
    let mut ends = Vec::new();
    for (account, slug) in [(setup.first, "firstdebrid"), (setup.second, "seconddebrid")] {
        ends.extend(setup.harness.scheduler.hold_account_host(
            account,
            &link,
            &limit_reached(slug),
            now,
        ));
    }
    let (status, created) = common::post_json(
        &setup.harness.router,
        "/api/v1/downloads",
        json!({ "url": LINK, "package_name": "held" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();

    let router = &setup.harness.router;
    let wait = common::eventually(common::WAIT, "the file never waited for an account", || {
        let id = id.clone();
        async move {
            let (_, rates) = common::get_json(router, "/api/v1/downloads/rates").await;
            rates["waiting_for_accounts"]
                .as_array()?
                .iter()
                .find(|wait| wait["id"] == id.as_str())
                .cloned()
        }
    })
    .await;

    assert_eq!(wait["host"], "rapidgator.net", "{wait}");
    let until: Timestamp = wait["until"]
        .as_str()
        .expect("until")
        .parse()
        .expect("timestamp");
    let earliest = ends.into_iter().min().expect("both pairs held");
    // The answer carries milliseconds; the hold keeps more.
    assert!(
        (until - earliest).as_secs().abs() <= 1,
        "the earliest end: {until}, not {earliest}"
    );
}
