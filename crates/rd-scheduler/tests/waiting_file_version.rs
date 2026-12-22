//! Which version of a plugin a waiting file runs on (RD-1620-16).
//!
//! A file is pinned to the resolver version that first resolved it. The dispatcher used to write
//! the pin as soon as it offered the file a place, so files that only waited behind a hoster's
//! limit stayed on the version of that day, and the update that repaired the hoster never
//! reached them.

use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use rd_core::{AccountId, DownloadFile, DownloadId, DownloadState, Failure, FailureKind};
use rd_plugin_api::{AccountStatus, ResolveRequest, ResolvedDownload, Resolver, ResolverMetadata};
use rd_scheduler::{FileSpec, PackageSpec, SchedulerConfig, SchedulerHandle};
use url::Url;

mod common;
use common::row;

const HOSTER: &str = "versions.test";
const PROVIDER: &str = "versionshoster";

/// `(version, path)` of every resolution, in order.
type Calls = Arc<Mutex<Vec<(String, String)>>>;

/// One version of a hoster's plugin, one file at a time. It notes each call, then hangs while
/// `hold` is set and refuses otherwise: no byte is needed to see which version was asked.
struct Version {
    metadata: ResolverMetadata,
    calls: Calls,
    hold: AtomicBool,
}

impl Version {
    fn new(version: &str, calls: &Calls, hold: bool) -> Arc<Self> {
        Arc::new(Self {
            metadata: ResolverMetadata {
                plugin_id: "019d0000-0000-7000-8000-000000162016"
                    .parse()
                    .expect("plugin id"),
                name: "versions hoster".to_owned(),
                version: version.to_owned(),
                provider_slug: PROVIDER.to_owned(),
                domains: vec![HOSTER.to_owned()],
                max_concurrent_downloads: 1,
                max_chunks_per_file: None,
                requires_account: true,
            },
            calls: Arc::clone(calls),
            hold: AtomicBool::new(hold),
        })
    }
}

#[async_trait]
impl Resolver for Version {
    fn metadata(&self) -> &ResolverMetadata {
        &self.metadata
    }

    fn matches(&self, url: &Url) -> bool {
        url.host_str() == Some(HOSTER)
    }

    async fn check_account(&self, _account_id: AccountId) -> Result<AccountStatus, Failure> {
        Err(Failure::new(FailureKind::Permanent, "not asked here"))
    }

    async fn resolve(&self, request: ResolveRequest) -> Result<ResolvedDownload, Failure> {
        rd_testkit::lock(&self.calls)
            .push((self.metadata.version.clone(), request.url.path().to_owned()));
        if self.hold.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        Err(Failure::new(FailureKind::Permanent, "gone"))
    }
}

async fn hoster_file(
    scheduler: &SchedulerHandle,
    directory: &Path,
    account_id: AccountId,
    path: &str,
) -> DownloadFile {
    let spec = PackageSpec {
        name: format!("package {}", DownloadId::new()),
        destination: directory.join("storage"),
        category_id: None,
        priority: Some(rd_core::DownloadPriority::default()),
        password: None,
        start_paused: false,
        postprocess_level: None,
        script: None,
        enrichment: Vec::new(),
    };
    let files = vec![FileSpec {
        source: format!("https://{HOSTER}{path}").parse().expect("url"),
        file_name: "file.bin".to_owned(),
        size: None,
        account_id: Some(account_id),
        proxy_profile_id: None,
        auth_profile: rd_core::AuthProfileSelection::Auto,
        kind: rd_core::DownloadKind::Http,
        media: None,
        remote_credential_id: None,
        replay: None,
        mirror_group: None,
        skipped: false,
        enrichment: Vec::new(),
        secret_fragment: None,
        source_set: None,
    }];
    let (_, files) = scheduler
        .enqueue_package(spec, files)
        .await
        .expect("enqueue");
    files.into_iter().next().expect("one file")
}

async fn eventually(what: &str, mut reached: impl AsyncFnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !reached().await {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn an_update_reaches_the_waiting_file_and_not_the_one_that_already_resolved() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_db::Database::open(directory.path().join("versions.sqlite3"))
        .await
        .expect("database");
    let secrets = rd_secrets::SecretStore::open(directory.path().join("secrets"))
        .await
        .expect("secrets");
    let scheduler = SchedulerHandle::start(
        database.clone(),
        SchedulerConfig {
            max_active_files: 4,
            ..SchedulerConfig::for_directory(directory.path().join("downloads"))
        },
        secrets,
        None,
        Vec::new(),
    )
    .await
    .expect("scheduler");
    let calls = Calls::default();
    let old = Version::new("1.0.0", &calls, true);
    scheduler
        .resolvers()
        .install_for_tests(vec![Arc::clone(&old) as Arc<dyn Resolver>]);
    let account = database
        .create_account(rd_db::NewAccount {
            provider: PROVIDER.to_owned(),
            label: "versions account".to_owned(),
            username: None,
            credential_mode: None,
            secret_ref: None,
            cookie_ref: None,
            proxy_profile_id: None,
            enabled: true,
        })
        .await
        .expect("account")
        .id;
    let version_of = async |id: DownloadId| {
        database
            .resolver_pin(id)
            .await
            .expect("pin")
            .map(|pin| pin.version)
    };

    let started = hoster_file(&scheduler, directory.path(), account, "/started").await;
    eventually("the first file is resolved", async || {
        rd_testkit::lock(&calls).len() == 1
    })
    .await;
    assert_eq!(version_of(started.id).await.as_deref(), Some("1.0.0"));
    let waiting = hoster_file(&scheduler, directory.path(), account, "/waiting").await;
    // The dispatcher looks every half second; it has offered the file a place by then.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(
        row(&database, waiting.id).await.state,
        DownloadState::Queued
    );
    assert_eq!(
        version_of(waiting.id).await,
        None,
        "a file that has not started is on no version"
    );

    // The update: the new version is the default, the old one is kept for the files on it.
    old.hold.store(false, Ordering::SeqCst);
    scheduler.resolvers().install_for_tests(vec![
        Version::new("2.0.0", &calls, false) as Arc<dyn Resolver>,
        Arc::clone(&old) as Arc<dyn Resolver>,
    ]);
    scheduler.pause(started.id).await.expect("pause");
    eventually("the waiting file is resolved", async || {
        rd_testkit::lock(&calls).len() == 2
    })
    .await;
    eventually("the first file is paused", async || {
        row(&database, started.id).await.state == DownloadState::Paused
    })
    .await;
    scheduler.resume(started.id).await.expect("resume");
    eventually("the first file is resolved again", async || {
        rd_testkit::lock(&calls).len() == 3
    })
    .await;

    let call = |version: &str, path: &str| (version.to_owned(), path.to_owned());
    assert_eq!(
        *rd_testkit::lock(&calls),
        [
            call("1.0.0", "/started"),
            call("2.0.0", "/waiting"),
            call("1.0.0", "/started"),
        ]
    );
    assert_eq!(version_of(waiting.id).await.as_deref(), Some("2.0.0"));
    assert_eq!(version_of(started.id).await.as_deref(), Some("1.0.0"));
    scheduler.shutdown().await.expect("shutdown");
}
