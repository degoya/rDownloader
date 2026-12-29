//! What a link check without an account sends to the hoster, how often it asks, and what it
//! makes of an answer that says nothing (RD-1640-02). A server on this machine stands in for the
//! hoster and keeps every request it got.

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
    AccountStatus, CheckRequest, HostHttpRequest, HostRequestValue, ResolveRequest,
    ResolvedDownload, Resolver, ResolverHost, ResolverMetadata,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use url::Url;

use super::{CheckGate, LINKS_PER_CALL};
use crate::native::{
    ResolverService,
    check_gate::MAX_REQUESTS,
    host::{with_own_network, with_send_timeout},
};

const PASSWORD: &str = "the-account-password";
const USERNAME: &str = "person@example.com";
const COOKIE: &str = "the-account-cookie";

/// The answer of a hoster that keeps the connection open and says nothing.
pub(super) const SILENT: u16 = 0;

/// A hoster that keeps every request and answers with the status `answer` gives for its number.
pub(super) struct Hoster {
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Hoster {
    pub(super) async fn start(answer: fn(usize) -> Option<u16>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("address").port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&requests);
        tokio::spawn(async move {
            let mut silent = Vec::new();
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut head = Vec::new();
                let mut buffer = [0_u8; 2048];
                while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                    match stream.read(&mut buffer).await {
                        Ok(0) | Err(_) => break,
                        Ok(read) => head.extend_from_slice(&buffer[..read]),
                    }
                }
                let number = {
                    let mut kept = kept.lock().expect("lock");
                    kept.push(String::from_utf8_lossy(&head).into_owned());
                    kept.len()
                };
                // `None` closes the connection without a word.
                if let Some(status) = answer(number) {
                    if status == SILENT {
                        silent.push(stream);
                        continue;
                    }
                    let reply = format!(
                        "HTTP/1.1 {status} Answer\r\nset-cookie: visitor=1\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok"
                    );
                    let _ = stream.write_all(reply.as_bytes()).await;
                }
            }
        });
        Self { port, requests }
    }

    /// A hoster nobody can connect to: nothing ever listens on port 0.
    pub(super) fn unreachable() -> Self {
        Self {
            port: 0,
            requests: Arc::default(),
        }
    }

    pub(super) fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("lock").clone()
    }
}

/// The hoster's plugin: one request a link, 200 is online, 404 gone, everything else unknown.
pub(super) struct Plugin {
    pub(super) metadata: ResolverMetadata,
    host: Arc<dyn ResolverHost>,
    port: u16,
    /// What the plugin puts into the address's query, for one that tries a credential.
    query: Vec<HostRequestValue>,
    pub(super) calls: AtomicUsize,
    /// The code of every request that failed, in order.
    failures: Mutex<Vec<String>>,
}

impl Plugin {
    pub(super) fn failures(&self) -> Vec<String> {
        self.failures.lock().expect("lock").clone()
    }
}

#[async_trait]
impl Resolver for Plugin {
    fn metadata(&self) -> &ResolverMetadata {
        &self.metadata
    }

    fn matches(&self, url: &Url) -> bool {
        url.host_str() == Some("rapidgator.net")
    }

    async fn check_account(&self, _account_id: AccountId) -> Result<AccountStatus, Failure> {
        Err(Failure::new(FailureKind::Permanent, "unused"))
    }

    async fn resolve(&self, _request: ResolveRequest) -> Result<ResolvedDownload, Failure> {
        Err(Failure::new(FailureKind::Permanent, "unused"))
    }

    async fn check(&self, request: CheckRequest) -> Result<Vec<PluginLinkCheck>, Failure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let mut results = Vec::new();
        for url in request.urls {
            let asked = HostHttpRequest {
                method: "GET".to_owned(),
                url: format!("http://127.0.0.1:{}{}", self.port, url.path())
                    .parse()
                    .expect("url"),
                query: self.query.clone(),
                headers: Vec::new(),
                body: Vec::new(),
                granted_secret: None,
                authority: rd_plugin_api::RequestAuthority::Manifest,
                write_methods: false,
            };
            let answer =
                with_own_network(true, self.host.http_request(&request.client, asked)).await;
            if let Err(failure) = &answer {
                let code = failure.code.clone().unwrap_or_default();
                self.failures.lock().expect("lock").push(code);
            }
            let status = match answer.map(|answer| answer.status) {
                Ok(200) => LinkStatus::Online,
                Ok(404) => LinkStatus::Offline,
                _ => LinkStatus::Unknown,
            };
            results.push(PluginLinkCheck {
                url,
                status,
                file_name: None,
                size: None,
            });
        }
        Ok(results)
    }
}

/// A service with a Rapidgator account that has a password and a cookie, and `hoster`'s plugin.
pub(super) async fn service(
    directory: &std::path::Path,
    hoster: &Hoster,
    query: Vec<HostRequestValue>,
) -> (ResolverService, Arc<Plugin>) {
    crate::native::register_bundled_providers_for_tests();
    let database = rd_db::Database::open(directory.join("db.sqlite"))
        .await
        .expect("database");
    let secrets = rd_secrets::SecretStore::open(directory.join("secrets"))
        .await
        .expect("secret store");
    let secret_ref = secrets
        .put_string(PASSWORD.to_owned())
        .await
        .expect("secret");
    let jar =
        format!("# Netscape HTTP Cookie File\n127.0.0.1\tFALSE\t/\tFALSE\t0\tsid\t{COOKIE}\n");
    let cookie_ref = secrets.put_string(jar).await.expect("cookies");
    database
        .create_account(rd_db::NewAccount {
            provider: "rapidgator".to_owned(),
            label: "Rapidgator".to_owned(),
            username: Some(USERNAME.to_owned()),
            credential_mode: None,
            secret_ref: Some(secret_ref),
            cookie_ref: Some(cookie_ref),
            proxy_profile_id: None,
            enabled: true,
        })
        .await
        .expect("account");
    let service = ResolverService::new(
        database,
        rd_http::ClientPool::default(),
        secrets,
        Arc::new(tokio::sync::RwLock::new(rd_http::NetworkDefaults::default())),
        None,
        crate::OwnEndpoints::default(),
    );
    let plugin = Arc::new(Plugin {
        metadata: ResolverMetadata {
            plugin_id: "019d0000-0000-7000-8000-000000000003"
                .parse()
                .expect("plugin id"),
            name: "Rapidgator".to_owned(),
            version: "1.0.0".to_owned(),
            provider_slug: "rapidgator".to_owned(),
            domains: vec!["rapidgator.net".to_owned()],
            max_concurrent_downloads: 1,
            max_chunks_per_file: None,
            requires_account: false,
        },
        host: service.host(),
        port: hoster.port,
        query,
        calls: AtomicUsize::new(0),
        failures: Mutex::default(),
    });
    service.install_for_tests(vec![Arc::clone(&plugin) as Arc<dyn Resolver>]);
    (service, plugin)
}

pub(super) fn links(count: usize) -> Vec<Url> {
    (0..count)
        .map(|number| {
            format!("https://rapidgator.net/file/{number}")
                .parse()
                .expect("url")
        })
        .collect()
}

pub(super) fn count(results: &[rd_core::LinkCheckResult], status: LinkStatus) -> usize {
    results
        .iter()
        .filter(|result| result.status == status)
        .count()
}

#[tokio::test]
async fn the_hoster_gets_no_credential_and_no_cookie_of_an_account() {
    let directory = tempfile::tempdir().expect("tempdir");
    let hoster = Hoster::start(|_| Some(200)).await;
    let (service, plugin) = service(directory.path(), &hoster, Vec::new()).await;

    let results = service
        .check_without_account(plugin.metadata.plugin_id, links(3))
        .await;

    assert_eq!(count(&results, LinkStatus::Online), 3, "{results:?}");
    let requests = hoster.requests();
    assert_eq!(requests.len(), 3);
    for request in requests {
        let lower = request.to_ascii_lowercase();
        // The hoster may get back what it set for this visitor itself, and nothing else.
        for cookie in lower.lines().filter(|line| line.starts_with("cookie:")) {
            assert_eq!(cookie, "cookie: visitor=1");
        }
        assert!(!lower.contains("\r\nauthorization:"), "{request}");
        for secret in [PASSWORD, USERNAME, COOKIE] {
            assert!(!request.contains(secret), "{request}");
        }
        let line = request.lines().next().expect("request line");
        assert!(!line.contains('?'), "no query: {line}");
    }
}

/// A plugin that asks for a credential in this check does not get its request out at all.
#[tokio::test]
async fn a_request_that_asks_for_a_credential_is_not_sent() {
    for template in ["{{secret:rapidgator_password}}", "{{username}}"] {
        let directory = tempfile::tempdir().expect("tempdir");
        let hoster = Hoster::start(|_| Some(200)).await;
        let query = vec![HostRequestValue {
            name: "value".to_owned(),
            value_template: template.to_owned(),
        }];
        let (service, plugin) = service(directory.path(), &hoster, query).await;

        let results = service
            .check_without_account(plugin.metadata.plugin_id, links(1))
            .await;

        assert_eq!(results[0].status, LinkStatus::Unknown, "{template}");
        assert_eq!(hoster.requests(), Vec::<String>::new(), "{template}");
    }
}

#[tokio::test]
async fn five_hundred_links_stay_under_the_cap() {
    let directory = tempfile::tempdir().expect("tempdir");
    let hoster = Hoster::start(|_| Some(200)).await;
    let (service, plugin) = service(directory.path(), &hoster, Vec::new()).await;
    let asked = links(500);

    let results = service
        .check_without_account(plugin.metadata.plugin_id, asked.clone())
        .await;

    let cap = MAX_REQUESTS as usize;
    assert_eq!(hoster.requests().len(), cap);
    assert_eq!(plugin.calls.load(Ordering::SeqCst), cap / LINKS_PER_CALL);
    assert_eq!(count(&results, LinkStatus::Online), cap);
    assert_eq!(count(&results, LinkStatus::Unknown), 500 - cap);
    let answered: Vec<Url> = results.into_iter().map(|result| result.url).collect();
    assert_eq!(answered, asked, "one answer a link, in order");
}

#[tokio::test]
async fn a_429_ends_the_run_at_this_hoster() {
    let directory = tempfile::tempdir().expect("tempdir");
    let hoster = Hoster::start(|number| Some(if number == 3 { 429 } else { 200 })).await;
    let (service, plugin) = service(directory.path(), &hoster, Vec::new()).await;

    let results = service
        .check_without_account(plugin.metadata.plugin_id, links(40))
        .await;

    assert_eq!(hoster.requests().len(), 3);
    assert_eq!(count(&results, LinkStatus::Online), 2);
    assert_eq!(count(&results, LinkStatus::Unknown), 38);
}

/// What is left of a run after a request that got no answer: nothing, in this call or a later one.
fn assert_ended_after_the_first(
    plugin: &Plugin,
    results: &[rd_core::LinkCheckResult],
    first: &str,
) {
    let failures = plugin.failures();
    assert_eq!(failures[0], first, "{failures:?}");
    assert_eq!(failures.len(), LINKS_PER_CALL, "{failures:?}");
    assert!(
        failures[1..]
            .iter()
            .all(|code| code == "plugin.check_limit_reached"),
        "{failures:?}"
    );
    assert_eq!(plugin.calls.load(Ordering::SeqCst), 1);
    assert_eq!(count(results, LinkStatus::Unknown), results.len());
}

/// A hoster that accepts and stays silent costs one timeout a run, not one a link.
#[tokio::test]
async fn a_hoster_that_never_answers_ends_the_run_with_the_first_timeout() {
    let directory = tempfile::tempdir().expect("tempdir");
    // Every later request would be answered, so a run that goes on shows as online links.
    let hoster = Hoster::start(|number| Some(if number == 1 { SILENT } else { 200 })).await;
    let (service, plugin) = service(directory.path(), &hoster, Vec::new()).await;
    service.set_check_pauses(&[]);

    let results = with_send_timeout(
        Duration::from_millis(500),
        service.check_without_account(plugin.metadata.plugin_id, links(40)),
    )
    .await;

    assert_ended_after_the_first(&plugin, &results, "plugin.http_timeout");
}

#[tokio::test]
async fn a_hoster_nobody_can_connect_to_ends_the_run() {
    let directory = tempfile::tempdir().expect("tempdir");
    let hoster = Hoster::unreachable();
    let (service, plugin) = service(directory.path(), &hoster, Vec::new()).await;
    service.set_check_pauses(&[]);

    let results = service
        .check_without_account(plugin.metadata.plugin_id, links(40))
        .await;

    assert_ended_after_the_first(&plugin, &results, "plugin.http_error");
}

/// Only an answer about the file counts: a refusal, a broken connection say nothing about it.
#[tokio::test]
async fn an_answer_that_says_nothing_about_the_file_is_unknown() {
    let directory = tempfile::tempdir().expect("tempdir");
    let hoster = Hoster::start(|number| match number {
        1 => Some(403),
        2 => Some(401),
        3 => Some(503),
        4 => None,
        _ => Some(404),
    })
    .await;
    let (service, plugin) = service(directory.path(), &hoster, Vec::new()).await;

    let mut results = Vec::new();
    for link in links(5) {
        results.extend(
            service
                .check_without_account(plugin.metadata.plugin_id, vec![link])
                .await,
        );
    }

    // The client may ask a broken connection again; what counts is that nothing is offline
    // before the hoster says so.
    assert_eq!(count(&results[..3], LinkStatus::Unknown), 3, "{results:?}");
    assert_eq!(count(&results, LinkStatus::Online), 0, "{results:?}");
    assert_eq!(results[4].status, LinkStatus::Offline);
}

#[tokio::test]
async fn a_run_past_its_time_asks_nothing_more() {
    let directory = tempfile::tempdir().expect("tempdir");
    let hoster = Hoster::start(|_| Some(200)).await;
    let (service, plugin) = service(directory.path(), &hoster, Vec::new()).await;

    let results = service
        .check_within(
            plugin.metadata.plugin_id,
            links(2),
            CheckGate::with(MAX_REQUESTS, Duration::ZERO),
        )
        .await;

    assert_eq!(count(&results, LinkStatus::Unknown), 2);
    assert_eq!(hoster.requests(), Vec::<String>::new());
}
