//! RD-1650-12: a link check without an account neither waits nor has a captcha solved. The
//! plugin gets the coded failure this check ends every request beyond its limit with, and the
//! link stays unknown whatever the plugin makes of it.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use rd_core::{AccountId, Failure, FailureKind, LinkStatus, PluginLinkCheck};
use rd_plugin_api::{
    AccountStatus, CaptchaAnswer, CaptchaChallenge, CaptchaSolver, CheckRequest, ImageChallenge,
    ResolveRequest, ResolvedDownload, Resolver, ResolverHost, ResolverMetadata,
};
use url::Url;

use super::ResolverService;

/// A solver that answers every captcha and counts them.
#[derive(Default)]
struct Solver(AtomicUsize);

#[async_trait]
impl CaptchaSolver for Solver {
    async fn solve(
        &self,
        _challenge: CaptchaChallenge,
        _limit: Duration,
    ) -> Result<CaptchaAnswer, Failure> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(CaptchaAnswer::Token("solved".to_owned()))
    }
}

/// What the plugin asks the host for before it answers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Pause {
    Wait,
    Captcha,
}

/// A plugin that pauses once a call and says `then` of the link, whatever came of it.
struct Plugin {
    metadata: ResolverMetadata,
    host: Arc<dyn ResolverHost>,
    pause: Pause,
    then: LinkStatus,
    outcomes: Mutex<Vec<Result<(), Failure>>>,
}

#[async_trait]
impl Resolver for Plugin {
    fn metadata(&self) -> &ResolverMetadata {
        &self.metadata
    }

    fn matches(&self, url: &Url) -> bool {
        url.host_str() == Some("hoster.example")
    }

    async fn check_account(&self, _account_id: AccountId) -> Result<AccountStatus, Failure> {
        Err(Failure::new(FailureKind::Permanent, "unused"))
    }

    async fn resolve(&self, _request: ResolveRequest) -> Result<ResolvedDownload, Failure> {
        Err(Failure::new(FailureKind::Permanent, "unused"))
    }

    async fn check(&self, request: CheckRequest) -> Result<Vec<PluginLinkCheck>, Failure> {
        let outcome = match self.pause {
            Pause::Wait => self.host.wait(&request.client, 1).await,
            Pause::Captcha => self
                .host
                .solve_captcha(
                    &request.client,
                    CaptchaChallenge::Image(ImageChallenge {
                        mime: "image/png".to_owned(),
                        data: vec![1],
                        prompt: None,
                    }),
                    Duration::from_secs(30),
                )
                .await
                .map(drop),
        };
        self.outcomes.lock().expect("lock").push(outcome);
        Ok(request
            .urls
            .into_iter()
            .map(|url| PluginLinkCheck {
                url,
                status: self.then,
                file_name: None,
                size: None,
            })
            .collect())
    }
}

#[tokio::test]
async fn a_check_without_an_account_neither_waits_nor_solves_a_captcha() {
    for (pause, then) in [
        (Pause::Wait, LinkStatus::Offline),
        (Pause::Captcha, LinkStatus::Offline),
        (Pause::Captcha, LinkStatus::Unknown),
    ] {
        let directory = tempfile::tempdir().expect("tempdir");
        let database = rd_db::Database::open(directory.path().join("db.sqlite"))
            .await
            .expect("database");
        let secrets = rd_secrets::SecretStore::open(directory.path().join("secrets"))
            .await
            .expect("secret store");
        let solver = Arc::new(Solver::default());
        let service = ResolverService::new(
            database,
            rd_http::ClientPool::default(),
            secrets,
            Arc::new(tokio::sync::RwLock::new(rd_http::NetworkDefaults::default())),
            Some(Arc::clone(&solver) as Arc<dyn CaptchaSolver>),
            crate::OwnEndpoints::default(),
        );
        let plugin = Arc::new(Plugin {
            metadata: ResolverMetadata {
                plugin_id: "019d0000-0000-7000-8000-000000165012"
                    .parse()
                    .expect("plugin id"),
                name: "Pausing".to_owned(),
                version: "1.0.0".to_owned(),
                provider_slug: "pausing".to_owned(),
                domains: vec!["hoster.example".to_owned()],
                max_concurrent_downloads: 1,
                max_chunks_per_file: None,
                requires_account: false,
            },
            host: service.host(),
            pause,
            then,
            outcomes: Mutex::default(),
        });
        service.install_for_tests(vec![Arc::clone(&plugin) as Arc<dyn Resolver>]);

        let results = service
            .check_without_account(
                plugin.metadata.plugin_id,
                vec!["https://hoster.example/file/1".parse().expect("url")],
            )
            .await;

        let outcomes = plugin.outcomes.lock().expect("lock").clone();
        let refused = outcomes[0].as_ref().expect_err("refused");
        assert_eq!(
            refused.code.as_deref(),
            Some("plugin.check_limit_reached"),
            "{pause:?}"
        );
        assert!(matches!(refused.category, FailureKind::Transient { .. }));
        assert_eq!(results[0].status, LinkStatus::Unknown, "{pause:?} {then:?}");
        assert_eq!(solver.0.load(Ordering::SeqCst), 0, "{pause:?}");

        // Outside this check both work as they always did.
        let client = crate::runtime::client_identity(None);
        service.host().wait(&client, 0).await.expect("waits");
    }
}
