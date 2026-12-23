//! RD-1630-01 -- what a pass reads to place the files of a hoster account.
//!
//! The provider gate asked the database twice for every waiting file with an account, also once
//! the plugin's places or the queue's were taken: a thousand waiting files cost two thousand
//! reads a pass. The reads are per pass and account now, and the list order decides as before.

use std::{path::Path, sync::Arc};

use rd_core::{AccountId, DownloadFile, DownloadId, Failure, FailureKind, Timestamp};
use rd_plugin_api::{AccountStatus, ResolveRequest, ResolvedDownload, Resolver, ResolverMetadata};
use url::Url;

use crate::{
    FileSpec, HoldSource, PackageSpec, SchedulerConfig, SchedulerHandle, queue_reads::QueueRead,
};

const HOSTER: &str = "long.test";
const PROVIDER: &str = "longhoster";

/// A resolver that never answers, so a started file keeps its place.
struct Unanswering(ResolverMetadata);

#[async_trait::async_trait]
impl Resolver for Unanswering {
    fn metadata(&self) -> &ResolverMetadata {
        &self.0
    }

    fn matches(&self, url: &Url) -> bool {
        url.host_str() == Some(HOSTER)
    }

    async fn check_account(&self, _account_id: AccountId) -> Result<AccountStatus, Failure> {
        Err(Failure::new(FailureKind::Permanent, "not asked here"))
    }

    async fn resolve(&self, _request: ResolveRequest) -> Result<ResolvedDownload, Failure> {
        std::future::pending().await
    }
}

/// A held queue of `places` with `count` files of one account whose plugin allows `at_once`; a
/// pass driven by the test still starts what it may.
async fn queue(
    directory: &Path,
    places: usize,
    at_once: u32,
    count: usize,
) -> (SchedulerHandle, Vec<DownloadFile>) {
    let database = rd_db::Database::open(directory.join("routes.sqlite3"))
        .await
        .expect("database");
    let secrets = rd_secrets::SecretStore::open(directory.join("secrets"))
        .await
        .expect("secrets");
    let scheduler = SchedulerHandle::start(
        database.clone(),
        SchedulerConfig {
            max_active_files: places,
            ..SchedulerConfig::for_directory(directory.join("downloads"))
        },
        secrets,
        None,
        Vec::new(),
    )
    .await
    .expect("scheduler");
    scheduler
        .set_network_hold(HoldSource::Power, Some("test.held"))
        .await;
    let metadata = ResolverMetadata {
        plugin_id: "019d0000-0000-7000-8000-000000163001"
            .parse()
            .expect("plugin id"),
        name: "unanswering hoster".to_owned(),
        version: "1.0.0".to_owned(),
        provider_slug: PROVIDER.to_owned(),
        domains: vec![HOSTER.to_owned()],
        max_concurrent_downloads: at_once,
        max_chunks_per_file: None,
        requires_account: true,
    };
    let resolver: Arc<dyn Resolver> = Arc::new(Unanswering(metadata));
    scheduler.resolvers().install_for_tests(vec![resolver]);
    let account = database
        .create_account(rd_db::NewAccount {
            provider: PROVIDER.to_owned(),
            label: "long account".to_owned(),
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
    let files = (0..count)
        .map(|index| FileSpec {
            source: format!("https://{HOSTER}/{index}").parse().expect("url"),
            file_name: format!("{index:04}.bin"),
            size: None,
            account_id: Some(account),
            proxy_profile_id: None,
            auth_profile: rd_core::AuthProfileSelection::default(),
            kind: rd_core::DownloadKind::Http,
            media: None,
            remote_credential_id: None,
            replay: None,
            mirror_group: None,
            skipped: false,
            enrichment: Vec::new(),
            secret_fragment: None,
            source_set: None,
        })
        .collect();
    let spec = PackageSpec {
        name: "long".to_owned(),
        destination: directory.join("storage"),
        category_id: None,
        priority: Some(rd_core::DownloadPriority::default()),
        password: None,
        start_paused: false,
        postprocess_level: None,
        script: None,
        enrichment: Vec::new(),
    };
    let (_, files) = scheduler
        .enqueue_package(spec, files)
        .await
        .expect("enqueue");
    (scheduler, files)
}

/// The files one pass starts, in list order, with its pin and account reads and its time.
async fn pass(
    scheduler: &SchedulerHandle,
    files: &[DownloadFile],
) -> (Vec<DownloadId>, [usize; 2]) {
    scheduler.reads.take();
    let begun = std::time::Instant::now();
    scheduler
        .dispatch_pass(Timestamp::now(), &mut std::collections::HashMap::new())
        .await
        .expect("pass");
    let reads = [QueueRead::ResolverPin, QueueRead::AccountProvider]
        .map(|read| scheduler.reads.count(read));
    // The figure RD-1630-01 records, before and after; nothing is asserted about time.
    println!(
        "pass over {} files: {:?}, reads {reads:?}",
        files.len(),
        begun.elapsed()
    );
    let active = scheduler.active.lock().await;
    let started = files
        .iter()
        .map(|file| file.id)
        .filter(|id| active.tokens.contains_key(id))
        .collect();
    (started, reads)
}

/// A place free and a thousand files with an account: the first starts, and the rest cost no
/// read of their own.
#[tokio::test]
async fn a_free_place_among_a_thousand_account_files_costs_one_read_each() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, files) = queue(directory.path(), 1, 10, 1_000).await;
    let (started, reads) = pass(&scheduler, &files).await;
    assert_eq!(started, [files[0].id], "the first of the list");
    assert_eq!(reads, [1, 1], "once a pass, not once a file");
}

/// The plugin's own limit is met before the queue's: still the first of the list start, and the
/// files that find it met cost no read either.
#[tokio::test]
async fn a_busy_plugin_costs_no_read_a_file() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, files) = queue(directory.path(), 5, 2, 1_000).await;
    let (started, reads) = pass(&scheduler, &files).await;
    assert_eq!(started, [files[0].id, files[1].id], "the first two");
    assert_eq!(reads, [1, 1], "once a pass, not once a file");
}
