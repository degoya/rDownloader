//! RD-1640-02: a multihoster that cannot check a link leaves the question to the next account and
//! then to the hoster's own plugin without an account; what nobody can answer is unknown, not an
//! error, and never changes which account downloads.
//!
//! Stand-in resolvers take the place of installed components: multihosters that list
//! rapidgator.net, and the hoster's own plugin, which answers without an account and records what
//! it was asked with.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use async_trait::async_trait;
use axum::http::StatusCode;
use rd_core::{
    AccountId, ByteCount, Failure, FailureKind, LinkCandidateState, LinkStatus, PluginLinkCheck,
};
use rd_plugin_api::{
    AccountStatus, CheckRequest, ClientIdentity, ResolveRequest, ResolvedDownload, Resolver,
    ResolverMetadata,
};
use serde_json::json;
use tokio::sync::Semaphore;
use url::Url;

use crate::common;

mod again;
mod waiting;

const LINK: &str = "https://rapidgator.net/file/0123456789abcdef/part1.rar.html";
const LINK_HOST: &str = "rapidgator.net";
/// A hoster of its own, which only the account that lists it covers.
const OTHER_HOST: &str = "keep2share.cc";
const OTHER_LINK: &str = "https://keep2share.cc/file/0123456789abc/part1.rar";

/// What a stand-in answers a check with.
#[derive(Clone, Copy)]
enum Answer {
    Status(LinkStatus),
    Refused(&'static str),
    Failed,
    /// No answer to the first checks, as many as it says, then online.
    SilentFor(usize),
}

struct StandIn {
    metadata: ResolverMetadata,
    answer: Answer,
    /// The host whose links it takes.
    host: &'static str,
    /// Holds every check until the test hands out a permit for it.
    hold: Option<Arc<Semaphore>>,
    /// Who each check came for, one entry per call.
    checks: Mutex<Vec<ClientIdentity>>,
    resolves: AtomicUsize,
}

impl StandIn {
    fn new(slug: &str, number: u32, requires_account: bool, answer: Answer) -> Self {
        Self {
            metadata: ResolverMetadata {
                plugin_id: format!("019d0000-0000-7000-8000-0000001640{number:02}")
                    .parse()
                    .expect("plugin id"),
                name: slug.to_owned(),
                version: "1.0.0".to_owned(),
                provider_slug: slug.to_owned(),
                domains: Vec::new(),
                max_concurrent_downloads: 1,
                max_chunks_per_file: None,
                requires_account,
            },
            answer,
            host: LINK_HOST,
            hold: None,
            checks: Mutex::default(),
            resolves: AtomicUsize::new(0),
        }
    }

    fn multihoster(slug: &str, number: u32, answer: Answer) -> Arc<Self> {
        Arc::new(Self::new(slug, number, true, answer))
    }

    /// A multihoster that covers [`OTHER_HOST`] alone and can check its links.
    fn other_multihoster(number: u32) -> Arc<Self> {
        Arc::new(Self {
            host: OTHER_HOST,
            ..Self::new(
                "otherdebrid",
                number,
                true,
                Answer::Status(LinkStatus::Online),
            )
        })
    }

    /// The hoster's own plugin, which needs no account.
    fn hoster(answer: Answer) -> Arc<Self> {
        Arc::new(Self::new("rapidgator", 99, false, answer))
    }

    /// The hoster's own plugin at a server that stays silent until `hold` has a permit.
    fn silent_hoster(hold: &Arc<Semaphore>) -> Arc<Self> {
        Arc::new(Self {
            hold: Some(Arc::clone(hold)),
            ..Self::new("rapidgator", 99, false, Answer::Status(LinkStatus::Online))
        })
    }

    fn checks(&self) -> usize {
        self.checks.lock().expect("lock").len()
    }
}

#[async_trait]
impl Resolver for StandIn {
    fn metadata(&self) -> &ResolverMetadata {
        &self.metadata
    }

    fn matches(&self, url: &Url) -> bool {
        url.host_str() == Some(self.host)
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
        self.resolves.fetch_add(1, Ordering::SeqCst);
        Err(Failure::new(FailureKind::Permanent, "nothing to download"))
    }

    async fn check(&self, request: CheckRequest) -> Result<Vec<PluginLinkCheck>, Failure> {
        self.checks
            .lock()
            .expect("lock")
            .push(request.client.clone());
        if let Some(hold) = &self.hold {
            hold.acquire().await.expect("never closed").forget();
        }
        let answer = match self.answer {
            Answer::SilentFor(tries) if self.checks() > tries => Answer::Status(LinkStatus::Online),
            answer => answer,
        };
        match answer {
            Answer::Status(status) => Ok(request
                .urls
                .into_iter()
                .map(|url| PluginLinkCheck {
                    url,
                    status,
                    file_name: (status == LinkStatus::Online).then(|| "part1.rar".to_owned()),
                    size: (status == LinkStatus::Online)
                        .then(|| ByteCount::new(4096).expect("size")),
                })
                .collect()),
            Answer::SilentFor(_) => Err(Failure::coded(
                FailureKind::Transient {
                    retry_after_seconds: None,
                },
                "plugin.http_timeout",
                "Resolver HTTP request timed out",
            )),
            Answer::Refused(code) => Err(Failure::coded(
                FailureKind::Unsupported,
                code,
                "This provider cannot check links",
            )),
            Answer::Failed => Err(Failure::coded(
                FailureKind::Permanent,
                "testdebrid.api_error",
                "The provider answered with an error",
            )),
        }
    }

    async fn hosters(&self, _account_id: AccountId) -> Result<Vec<String>, Failure> {
        Ok(vec![self.host.to_owned()])
    }
}

struct Setup {
    harness: common::Harness,
    _directory: tempfile::TempDir,
}

/// A service with an account for each of `multihosters`, in that order, and `hoster` installed.
async fn setup(multihosters: &[&Arc<StandIn>], hoster: Option<&Arc<StandIn>>) -> Setup {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let resolvers = multihosters
        .iter()
        .copied()
        .chain(hoster)
        .map(|resolver| Arc::clone(resolver) as Arc<dyn Resolver>)
        .collect();
    harness.scheduler.resolvers().install_for_tests(resolvers);
    for multihoster in multihosters {
        let provider = multihoster.metadata.provider_slug.clone();
        harness
            .database
            .create_account(rd_db::NewAccount {
                label: format!("{provider} account"),
                provider,
                username: None,
                credential_mode: None,
                secret_ref: None,
                cookie_ref: None,
                proxy_profile_id: None,
                enabled: true,
            })
            .await
            .expect("account");
    }
    Setup {
        harness,
        _directory: directory,
    }
}

async fn hand_over(harness: &common::Harness, enqueue: bool) {
    hand_over_link(harness, LINK, enqueue).await;
}

async fn hand_over_link(harness: &common::Harness, link: &str, enqueue: bool) {
    let (status, body) = common::post_json(
        &harness.router,
        "/api/v1/collector/batches",
        json!({ "text": link, "source": "manual", "enqueue": enqueue }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// Pastes [`LINK`] into the LinkGrabber and waits for its recorded check.
async fn checked(harness: &common::Harness) -> rd_core::LinkCandidate {
    hand_over(harness, false).await;
    let database = &harness.database;
    common::eventually(common::WAIT, "the link was never checked", || async move {
        database
            .list_candidates()
            .await
            .expect("candidates")
            .into_iter()
            .find(|candidate| {
                candidate.checked_at.is_some() && candidate.state != LinkCandidateState::Checking
            })
    })
    .await
}

/// The multihosters that leave a link unanswered today, and how each of them does it.
const WITHOUT_AN_ANSWER: [(&str, Answer); 7] = [
    ("premiumto", Answer::Refused("link.check_unsupported")),
    ("alldebrid", Answer::Refused("link.check_unsupported")),
    ("debridlink", Answer::Refused("link.check_unsupported")),
    ("linksnappy", Answer::Refused("link.check_unsupported")),
    ("offcloud", Answer::Refused("offcloud.check_unsupported")),
    ("realdebrid", Answer::Status(LinkStatus::Unknown)),
    ("premiumize", Answer::Status(LinkStatus::Unknown)),
];

#[tokio::test]
async fn a_link_its_multihoster_cannot_check_is_checked_at_the_hoster_without_an_account() {
    for (number, (slug, answer)) in (1..).zip(WITHOUT_AN_ANSWER) {
        let multihoster = StandIn::multihoster(slug, number, answer);
        let hoster = StandIn::hoster(Answer::Status(LinkStatus::Online));
        let setup = setup(&[&multihoster], Some(&hoster)).await;

        let found = checked(&setup.harness).await;

        assert_eq!(found.state, LinkCandidateState::Online, "{slug}: {found:?}");
        assert_eq!(found.file_name.as_deref(), Some("part1.rar"), "{slug}");
        assert_eq!(found.size.map(ByteCount::get), Some(4096), "{slug}");
        assert_eq!(found.error_code, None, "{slug}");
        assert_eq!(multihoster.checks(), 1, "{slug} is asked first");
        let asked = hoster.checks.lock().expect("lock").clone();
        assert_eq!(asked.len(), 1, "{slug}");
        assert_eq!(asked[0].account_id, None, "{slug}: no account goes along");
        assert_eq!(asked[0].proxy_profile_id, None, "{slug}");
    }
}

#[tokio::test]
async fn a_file_the_hoster_reports_gone_is_offline() {
    let multihoster =
        StandIn::multihoster("testdebrid", 11, Answer::Refused("link.check_unsupported"));
    let hoster = StandIn::hoster(Answer::Status(LinkStatus::Offline));
    let setup = setup(&[&multihoster], Some(&hoster)).await;

    let found = checked(&setup.harness).await;

    assert_eq!(found.state, LinkCandidateState::Offline, "{found:?}");
    assert!(found.state.is_enqueueable());
}

#[tokio::test]
async fn another_multihoster_that_can_check_is_asked_before_the_hoster() {
    let first = StandIn::multihoster("testdebrid", 21, Answer::Refused("link.check_unsupported"));
    let second = StandIn::multihoster("otherdebrid", 22, Answer::Status(LinkStatus::Online));
    let hoster = StandIn::hoster(Answer::Status(LinkStatus::Offline));
    let setup = setup(&[&first, &second], Some(&hoster)).await;

    let found = checked(&setup.harness).await;

    assert_eq!(found.state, LinkCandidateState::Online, "{found:?}");
    assert_eq!((first.checks(), second.checks()), (1, 1));
    assert_eq!(hoster.checks(), 0, "a clear answer ends the search");
}

/// The check only ever answers the question whether the file is there.
#[tokio::test]
async fn the_download_starts_at_the_multihoster_after_the_hoster_checked() {
    let multihoster =
        StandIn::multihoster("testdebrid", 31, Answer::Refused("link.check_unsupported"));
    let hoster = StandIn::hoster(Answer::Status(LinkStatus::Online));
    let setup = setup(&[&multihoster], Some(&hoster)).await;

    hand_over(&setup.harness, true).await;

    common::eventually(common::WAIT, "the multihoster was never asked", || {
        let multihoster = &multihoster;
        async move { (multihoster.resolves.load(Ordering::SeqCst) > 0).then_some(()) }
    })
    .await;
    assert_eq!(hoster.checks(), 1);
    assert_eq!(hoster.resolves.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_link_nobody_can_check_is_unknown_and_not_an_error() {
    let refusing = Answer::Refused("link.check_unsupported");
    for (number, hoster) in [
        (41, None),
        (42, Some(StandIn::hoster(refusing))),
        (
            43,
            Some(StandIn::hoster(Answer::Status(LinkStatus::Unknown))),
        ),
        (44, Some(StandIn::hoster(Answer::Failed))),
    ] {
        let multihoster = StandIn::multihoster("testdebrid", number, refusing);
        let setup = setup(&[&multihoster], hoster.as_ref()).await;

        let found = checked(&setup.harness).await;

        assert_eq!(found.state, LinkCandidateState::Unsupported, "{found:?}");
        assert_eq!(
            found.error_code.as_deref(),
            Some("collector.check_not_possible"),
            "{number}"
        );
    }
}

/// Red stays for a check that really failed, and the hoster is not asked instead.
#[tokio::test]
async fn a_check_that_failed_stays_an_error() {
    let multihoster = StandIn::multihoster("testdebrid", 51, Answer::Failed);
    let hoster = StandIn::hoster(Answer::Status(LinkStatus::Online));
    let setup = setup(&[&multihoster], Some(&hoster)).await;

    let found = checked(&setup.harness).await;

    assert_eq!(found.state, LinkCandidateState::Error, "{found:?}");
    assert_eq!(found.error_code.as_deref(), Some("testdebrid.api_error"));
    assert_eq!(multihoster.checks(), 1, "a real failure is not asked again");
    assert_eq!(hoster.checks(), 0);
}

/// Switches the check at the hoster off, which is on until then.
async fn switch_off(harness: &common::Harness) {
    let router = &harness.router;
    let (_, mut settings) = common::get_json(router, "/api/v1/settings").await;
    assert_eq!(settings["check_links_at_hoster"], true, "on by default");
    settings["check_links_at_hoster"] = json!(false);
    // The harness runs with the login off, which the document has to say.
    settings["admin_login_disabled"] = json!(true);
    let (status, body) = common::put_json(router, "/api/v1/settings", settings).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn the_switch_is_on_by_default_and_off_asks_no_hoster() {
    let multihoster =
        StandIn::multihoster("testdebrid", 61, Answer::Refused("link.check_unsupported"));
    let hoster = StandIn::hoster(Answer::Status(LinkStatus::Online));
    let setup = setup(&[&multihoster], Some(&hoster)).await;
    switch_off(&setup.harness).await;

    let found = checked(&setup.harness).await;

    assert_eq!(found.state, LinkCandidateState::Unsupported, "{found:?}");
    assert_eq!(hoster.checks(), 0, "off means no request to the hoster");
}

/// What nobody could check is still handed on by itself, as an inconclusive check always was.
#[tokio::test]
async fn a_hand_over_takes_a_link_nobody_could_check() {
    let multihoster =
        StandIn::multihoster("testdebrid", 71, Answer::Refused("link.check_unsupported"));
    let setup = setup(&[&multihoster], None).await;

    hand_over(&setup.harness, true).await;

    let router = &setup.harness.router;
    let row = common::eventually(common::WAIT, "the link was never queued", || async move {
        let (_, rows) = common::get_json(router, "/api/v1/downloads").await;
        rows.as_array()?.first().cloned()
    })
    .await;
    assert_eq!(row["source"], LINK, "{row}");
}
