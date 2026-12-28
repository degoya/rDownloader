//! A hoster that limits the connections of an account (RD-1600-09).
//!
//! DDownload refuses the link of a further file with `503` once an account's files hold every
//! connection it allows. With ten chunks a file, two files held them all; the third was
//! resolved anyway, refused, retried with a new link each time and ended `failed`. These cases
//! run the real scheduler against a resolver that probes its link like the plugin does and a
//! file server with a connection limit: every file completes, no attempt is spent on a full
//! account, and once the limit is learned no further link is made that cannot be used.

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use rd_core::{AccountId, DownloadFile, DownloadId, DownloadState, Failure, FailureKind};
use rd_plugin_api::{AccountStatus, ResolveRequest, ResolvedDownload, Resolver, ResolverMetadata};
use rd_scheduler::{FileSpec, PackageSpec, SchedulerConfig, SchedulerHandle};
use url::Url;

#[path = "account_connections/cases.rs"]
mod cases;
mod common;
#[path = "account_connections/limited_server.rs"]
mod limited_server;
#[path = "account_connections/pace.rs"]
mod pace;
use common::row;
use limited_server::LimitedServer;

const MIB: u64 = 1024 * 1024;
const HOSTER: &str = "slots.test";
const PROVIDER: &str = "slotshoster";

/// A hoster resolver that makes a link for each call — the form a premium flow sends — and
/// probes it with `bytes=0-0`, handing a link the probe found refused with `503` out the way the
/// plugin does (RD-1610-01).
struct ProbingHoster {
    metadata: ResolverMetadata,
    server: LimitedServer,
    links: Arc<AtomicUsize>,
    refused: Arc<AtomicUsize>,
    client: reqwest::Client,
}

#[async_trait]
impl Resolver for ProbingHoster {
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
        self.links.fetch_add(1, Ordering::SeqCst);
        let code = request.url.path().trim_matches('/').to_owned();
        let link = self.server.link(&code);
        let probe = self
            .client
            .get(link.clone())
            .header("Range", "bytes=0-0")
            .send()
            .await
            .map_err(|error| {
                Failure::new(
                    FailureKind::Transient {
                        retry_after_seconds: None,
                    },
                    error.to_string(),
                )
            })?;
        let status = probe.status().as_u16();
        drop(probe);
        // A `503` is a busy account, not a broken link: the plugin hands the link out, and the
        // scheduler's own request meets the same refusal and keeps it (RD-1610-01).
        if status == 503 {
            self.refused.fetch_add(1, Ordering::SeqCst);
        } else if status >= 500 {
            return Err(Failure::coded(
                FailureKind::Transient {
                    retry_after_seconds: None,
                },
                "ddownload.http_error",
                format!("HTTP {status}"),
            )
            .with_param("status", status)
            .with_param("step", "link"));
        }
        Ok(ResolvedDownload {
            url: link,
            file_name: Some(format!("{code}.bin")),
            size: rd_core::ByteCount::new(self.server.size_of(&code)).ok(),
            headers: Vec::new(),
            checksum: None,
            client: request.client,
        })
    }
}

/// What the hoster was asked: the links it made, and those its own probe found refused and
/// handed out all the same.
struct Asked {
    links: Arc<AtomicUsize>,
    refused: Arc<AtomicUsize>,
}

/// `chunk_limit` is the manifest's `max_chunks_per_file`.
fn install(scheduler: &SchedulerHandle, server: &LimitedServer, chunk_limit: Option<u32>) -> Asked {
    let links = Arc::new(AtomicUsize::new(0));
    let refused = Arc::new(AtomicUsize::new(0));
    let resolver: Arc<dyn Resolver> = Arc::new(ProbingHoster {
        metadata: ResolverMetadata {
            plugin_id: "019d0000-0000-7000-8000-000000160901"
                .parse()
                .expect("plugin id"),
            name: "probing hoster".to_owned(),
            version: "1.0.0".to_owned(),
            provider_slug: PROVIDER.to_owned(),
            domains: vec![HOSTER.to_owned()],
            max_concurrent_downloads: 10,
            max_chunks_per_file: chunk_limit,
            requires_account: true,
        },
        server: server.clone(),
        links: Arc::clone(&links),
        refused: Arc::clone(&refused),
        client: reqwest::Client::new(),
    });
    scheduler.resolvers().install_for_tests(vec![resolver]);
    Asked { links, refused }
}

async fn start(directory: &Path, database: &rd_db::Database, chunks: usize) -> SchedulerHandle {
    let secrets = rd_secrets::SecretStore::open(directory.join("secrets"))
        .await
        .expect("secrets");
    SchedulerHandle::start(
        database.clone(),
        SchedulerConfig {
            max_active_files: 10,
            max_chunks_per_file: chunks,
            ..SchedulerConfig::for_directory(directory.join("downloads"))
        },
        secrets,
        None,
        Vec::new(),
    )
    .await
    .expect("scheduler")
}

async fn account(database: &rd_db::Database) -> AccountId {
    database
        .create_account(rd_db::NewAccount {
            provider: PROVIDER.to_owned(),
            label: "slots account".to_owned(),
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

async fn hoster_files(
    scheduler: &SchedulerHandle,
    directory: &Path,
    account_id: AccountId,
    count: usize,
) -> Vec<DownloadFile> {
    hoster_files_from(scheduler, directory, account_id, 0, count).await
}

/// [`hoster_files`] in a package of its own, numbered from `first`.
async fn hoster_files_from(
    scheduler: &SchedulerHandle,
    directory: &Path,
    account_id: AccountId,
    first: usize,
    count: usize,
) -> Vec<DownloadFile> {
    let names: Vec<String> = (first..first + count)
        .map(|index| format!("file{index:02}"))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    named_files(scheduler, directory, account_id, &names).await
}

/// One package of the files with these codes at the hoster.
async fn named_files(
    scheduler: &SchedulerHandle,
    directory: &Path,
    account_id: AccountId,
    names: &[&str],
) -> Vec<DownloadFile> {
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
    let files = names
        .iter()
        .map(|name| FileSpec {
            source: format!("https://{HOSTER}/{name}").parse().expect("url"),
            file_name: format!("{name}.bin"),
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
        })
        .collect();
    let (_, files) = scheduler
        .enqueue_package(spec, files)
        .await
        .expect("enqueue");
    files
}

/// Waits until every file is finished one way or another, at most 60 s; answers the rows.
async fn settled(database: &rd_db::Database, files: &[DownloadFile]) -> Vec<DownloadFile> {
    let mut rows = Vec::new();
    for _ in 0..600 {
        rows.clear();
        for file in files {
            rows.push(row(database, file.id).await);
        }
        if rows
            .iter()
            .all(|file| matches!(file.state, DownloadState::Completed | DownloadState::Failed))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    rows
}

/// Six files of four chunks on an account of eight connections: two run, the third's link is
/// refused once, which teaches the limit, and from then on every file waits for free
/// connections before it is resolved. Every file completes without a spent attempt.
#[tokio::test]
async fn a_full_account_resolves_no_further_link_and_spends_no_attempt() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_db::Database::open(directory.path().join("slots.sqlite3"))
        .await
        .expect("database");
    let server = LimitedServer::start(16 * MIB, 8).await;
    let scheduler = start(directory.path(), &database, 4).await;
    let asked = install(&scheduler, &server, None);
    let account = account(&database).await;
    let files = hoster_files(&scheduler, directory.path(), account, 6).await;

    let rows = settled(&database, &files).await;
    for file in &rows {
        assert_eq!(
            file.state,
            DownloadState::Completed,
            "{}: {:?}",
            file.file_name,
            file.last_error
        );
        assert_eq!(
            file.retry_count, 0,
            "{}: an attempt was spent: {:?}",
            file.file_name, file.last_error
        );
    }
    let refused = asked.refused.load(Ordering::SeqCst);
    assert!(
        refused <= 2,
        "only files that started before the limit was learned meet it at the link: {refused}"
    );
    assert_eq!(
        asked.links.load(Ordering::SeqCst),
        files.len(),
        "one form per file, also for a link the plugin's own probe found refused ({refused})"
    );
    scheduler.shutdown().await.expect("shutdown");
}

/// Ten connections, four chunks a file: the third file's probe still gets through, and its
/// chunks meet the limit in the transfer. The engine holds the refused chunks until one of the
/// file's own ends, or the file waits for a free connection; no attempt is spent either way.
#[tokio::test]
async fn a_limit_between_two_files_chunks_costs_no_attempt() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_db::Database::open(directory.path().join("uneven.sqlite3"))
        .await
        .expect("database");
    let server = LimitedServer::start(16 * MIB, 10).await;
    let scheduler = start(directory.path(), &database, 4).await;
    let asked = install(&scheduler, &server, None);
    let account = account(&database).await;
    let files = hoster_files(&scheduler, directory.path(), account, 6).await;

    let rows = settled(&database, &files).await;
    for file in &rows {
        assert_eq!(
            file.state,
            DownloadState::Completed,
            "{}: {:?}",
            file.file_name,
            file.last_error
        );
        assert_eq!(
            file.retry_count, 0,
            "{}: an attempt was spent: {:?}",
            file.file_name, file.last_error
        );
    }
    let refused = asked.refused.load(Ordering::SeqCst);
    assert!(
        refused <= 2,
        "only files that started before the limit was learned meet it at the link: {refused}"
    );
    assert_eq!(
        asked.links.load(Ordering::SeqCst),
        files.len(),
        "one form per file, also for a link the plugin's own probe found refused ({refused})"
    );
    scheduler.shutdown().await.expect("shutdown");
}

/// One file alone may use every connection the account has: it is planned in all ten chunks and
/// nothing is refused. (How many run at once is the per-host limit's.)
#[tokio::test]
async fn one_file_alone_runs_on_all_its_chunks() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_db::Database::open(directory.path().join("alone.sqlite3"))
        .await
        .expect("database");
    // Chunks are at least 4 MiB (`rd-http`), so ten of them want 40 MiB.
    let server = LimitedServer::start(40 * MIB, 10).await;
    let scheduler = start(directory.path(), &database, 10).await;
    let asked = install(&scheduler, &server, None);
    let account = account(&database).await;
    let files = hoster_files(&scheduler, directory.path(), account, 1).await;

    let rows = settled(&database, &files).await;
    assert_eq!(
        rows[0].state,
        DownloadState::Completed,
        "{:?}",
        rows[0].last_error
    );
    assert_eq!(asked.links.load(Ordering::SeqCst), 1);
    assert_eq!(server.refused.load(Ordering::SeqCst), 0);
    let transfer = database.load_transfer(files[0].id).await.expect("transfer");
    assert_eq!(transfer.chunks.len(), 10, "planned in all ten chunks");
    scheduler.shutdown().await.expect("shutdown");
}

/// DDownload's case: ten files at the setting's ten chunks on an account of ten connections.
/// The account's free connections are shared out between the files, so none ends `failed` and
/// none needs a second link.
#[tokio::test]
async fn ten_files_share_the_accounts_connections() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_db::Database::open(directory.path().join("ten_files.sqlite3"))
        .await
        .expect("database");
    // Four chunks a file at most (`rd-http`'s 4 MiB floor): forty wanted, ten allowed.
    let server = LimitedServer::start(16 * MIB, 10).await;
    let scheduler = start(directory.path(), &database, 10).await;
    let asked = install(&scheduler, &server, None);
    let account = account(&database).await;
    let files = hoster_files(&scheduler, directory.path(), account, 10).await;

    let rows = settled(&database, &files).await;
    for row in &rows {
        assert_eq!(row.state, DownloadState::Completed, "{:?}", row.last_error);
        assert_eq!(
            row.retry_count, 0,
            "{}: {:?}",
            row.file_name, row.last_error
        );
    }
    // How many probes met the full account is timing, not a promise (RD-1630-03): until a `503`
    // taught the limit, a file that resolves faster opens its chunks while another still probes.
    // Such a link is kept, so the promise is one link a file and no attempt spent.
    let refused = asked.refused.load(Ordering::SeqCst);
    assert_eq!(
        asked.links.load(Ordering::SeqCst),
        10,
        "one link a file, {refused} of them refused at the probe"
    );
    scheduler.shutdown().await.expect("shutdown");
}

/// The plugin's own probe meets the limit (RD-1610-01): the first file holds four connections,
/// the account's other four are held elsewhere, and the second file's link is refused at the
/// probe. The plugin hands it out all the same, the scheduler keeps it while the file waits,
/// and the file completes on that link: one form per file, no attempt spent.
#[tokio::test]
async fn a_link_refused_at_the_plugins_probe_costs_no_second_form() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_db::Database::open(directory.path().join("probe.sqlite3"))
        .await
        .expect("database");
    let server = LimitedServer::start(16 * MIB, 8).await;
    let scheduler = start(directory.path(), &database, 4).await;
    let asked = install(&scheduler, &server, None);
    let account = account(&database).await;

    let mut files = hoster_files_from(&scheduler, directory.path(), account, 0, 1).await;
    for _ in 0..100 {
        if server.peak.load(Ordering::SeqCst) >= 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        server.peak.load(Ordering::SeqCst) >= 4,
        "the first file holds its chunks"
    );
    server.occupy(4);
    files.extend(hoster_files_from(&scheduler, directory.path(), account, 1, 1).await);
    for _ in 0..100 {
        if asked.refused.load(Ordering::SeqCst) >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        asked.refused.load(Ordering::SeqCst),
        1,
        "the second file's link was refused at the plugin's probe"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    server.release();

    let rows = settled(&database, &files).await;
    for file in &rows {
        assert_eq!(
            file.state,
            DownloadState::Completed,
            "{}: {:?}",
            file.file_name,
            file.last_error
        );
        assert_eq!(
            file.retry_count, 0,
            "{}: an attempt was spent: {:?}",
            file.file_name, file.last_error
        );
    }
    assert_eq!(
        asked.links.load(Ordering::SeqCst),
        2,
        "one form per file, also for the link the probe found refused"
    );
    scheduler.shutdown().await.expect("shutdown");
}
