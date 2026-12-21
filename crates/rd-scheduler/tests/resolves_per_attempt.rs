//! How often a hoster link is resolved, and which bytes its file server is asked for (RD-1591-01).
//!
//! A premium hoster may count a download when its direct link is made rather than by the bytes
//! that follow, so every resolution can cost the file's size. These cases run the real
//! scheduler against a resolver that counts its calls and a local file server that records every
//! request, and pin what one file costs: one resolution per attempt, every byte asked for once.
//!
//! The retry after a `403` on the transfer resolved twice: the worker still held the row as
//! `RetryWait` read it, with the `403` as its last error, so the pre-resume check judged the
//! address the attempt had resolved a moment before stale and resolved the link once more.

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use rd_core::{AccountId, DownloadFile, DownloadId, DownloadState, Failure, FailureKind};
use rd_plugin_api::{AccountStatus, ResolveRequest, ResolvedDownload, Resolver, ResolverMetadata};
use rd_scheduler::{FileSpec, PackageSpec, SchedulerConfig, SchedulerHandle};
use url::Url;

mod common;
#[path = "resolves_per_attempt/file_server.rs"]
mod file_server;
use common::row;
use file_server::{FileServer, requested_bytes};

const MIB: u64 = 1024 * 1024;
const HOSTER: &str = "ddl.test";

// -- the hoster --------------------------------------------------------------------------------

/// A hoster resolver that counts its calls. While `fail_next` is set, the next call answers
/// what ddownload's premium flow answers for a page without the file.
struct CountingHoster {
    metadata: ResolverMetadata,
    link: Url,
    size: u64,
    calls: Arc<AtomicUsize>,
    fail_next: Arc<AtomicBool>,
}

#[async_trait]
impl Resolver for CountingHoster {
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
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail_next.swap(false, Ordering::SeqCst) {
            return Err(Failure::coded(
                FailureKind::AccountInvalid,
                "ddownload.no_premium_file",
                "The hoster served a page instead of the file",
            ));
        }
        Ok(ResolvedDownload {
            url: self.link.clone(),
            file_name: Some("file.bin".to_owned()),
            size: rd_core::ByteCount::new(self.size).ok(),
            headers: Vec::new(),
            checksum: None,
            client: request.client,
        })
    }
}

struct Hoster {
    calls: Arc<AtomicUsize>,
    fail_next: Arc<AtomicBool>,
}

fn install(scheduler: &SchedulerHandle, server: &FileServer) -> Hoster {
    let calls = Arc::new(AtomicUsize::new(0));
    let fail_next = Arc::new(AtomicBool::new(false));
    let resolver: Arc<dyn Resolver> = Arc::new(CountingHoster {
        metadata: ResolverMetadata {
            plugin_id: "019d0000-0000-7000-8000-000000159101"
                .parse()
                .expect("plugin id"),
            name: "counting hoster".to_owned(),
            version: "1.0.0".to_owned(),
            provider_slug: "countinghoster".to_owned(),
            domains: vec![HOSTER.to_owned()],
            max_concurrent_downloads: 1,
            max_chunks_per_file: None,
            requires_account: false,
        },
        link: server.link(),
        size: server.size,
        calls: Arc::clone(&calls),
        fail_next: Arc::clone(&fail_next),
    });
    scheduler.resolvers().install_for_tests(vec![resolver]);
    Hoster { calls, fail_next }
}

// -- the scheduler -----------------------------------------------------------------------------

async fn start(directory: &Path, database: &rd_db::Database, chunks: usize) -> SchedulerHandle {
    let secrets = rd_secrets::SecretStore::open(directory.join("secrets"))
        .await
        .expect("secrets");
    SchedulerHandle::start(
        database.clone(),
        SchedulerConfig {
            max_active_files: 1,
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

async fn hoster_file(
    scheduler: &SchedulerHandle,
    directory: &Path,
    account_id: Option<AccountId>,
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
        source: format!("https://{HOSTER}/abc123").parse().expect("url"),
        file_name: "file.bin".to_owned(),
        size: None,
        account_id,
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

/// Waits until `done` holds for the row of `id`, at most 30 s; answers the last row seen.
async fn until(
    database: &rd_db::Database,
    id: DownloadId,
    done: impl Fn(&DownloadFile) -> bool,
) -> DownloadFile {
    let mut seen = row(database, id).await;
    for _ in 0..300 {
        if done(&seen) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        seen = row(database, id).await;
    }
    seen
}

// -- the cases ---------------------------------------------------------------------------------

/// One attempt, four chunks: the link is resolved once, and every byte is asked for once.
#[tokio::test]
async fn a_download_in_four_chunks_resolves_once_and_asks_for_each_byte_once() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_db::Database::open(directory.path().join("clean.sqlite3"))
        .await
        .expect("database");
    let server = FileServer::start(32 * MIB).await;
    let scheduler = start(directory.path(), &database, 4).await;
    let hoster = install(&scheduler, &server);
    let file = hoster_file(&scheduler, directory.path(), None).await;

    let done = until(&database, file.id, |file| {
        file.state == DownloadState::Completed
    })
    .await;
    assert_eq!(
        done.state,
        DownloadState::Completed,
        "{:?}",
        done.last_error
    );
    assert_eq!(hoster.calls.load(Ordering::SeqCst), 1, "resolutions");
    let seen = server.seen();
    assert!(
        seen.iter()
            .all(|request| request.method == "HEAD" || request.range.is_some()),
        "a GET without a range asks for the whole file: {seen:?}"
    );
    assert_eq!(
        requested_bytes(&seen, server.size),
        // The probe's `bytes=0-0`, when the HEAD did not answer, is the only byte asked twice.
        server.size + u64::from(seen.iter().any(|r| r.range.as_deref() == Some("bytes=0-0"))),
        "bytes asked for: {seen:?}"
    );
    scheduler.shutdown().await.expect("shutdown");
}

/// A pause, a resume that meets an account failure, and the resume after it: one resolution
/// per attempt — three in all — and the bytes already on disk are not asked for again. The
/// resume from `Blocked` clears the failure, so the third attempt starts clean.
#[tokio::test]
async fn a_resume_after_an_account_failure_resolves_once_per_attempt() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_db::Database::open(directory.path().join("resume.sqlite3"))
        .await
        .expect("database");
    let server = FileServer::start(24 * MIB).await;
    server.stall_at.store(10 * MIB, Ordering::SeqCst);
    let scheduler = start(directory.path(), &database, 1).await;
    let hoster = install(&scheduler, &server);
    let file = hoster_file(&scheduler, directory.path(), None).await;

    // Attempt 1: the body stops at 10 MiB; the 8 MiB checkpoint is on disk, then a pause.
    let running = until(&database, file.id, |file| {
        file.committed_bytes.get() >= 8 * MIB
    })
    .await;
    assert!(running.committed_bytes.get() >= 8 * MIB, "{running:?}");
    scheduler.pause(file.id).await.expect("pause");
    let paused = until(&database, file.id, |file| {
        file.state == DownloadState::Paused
    })
    .await;
    assert_eq!(paused.state, DownloadState::Paused);
    let kept = paused.committed_bytes.get();

    // Attempt 2: the hoster serves a page instead of the file.
    hoster.fail_next.store(true, Ordering::SeqCst);
    scheduler.resume(file.id).await.expect("resume");
    let blocked = until(&database, file.id, |file| {
        file.state == DownloadState::Blocked
    })
    .await;
    assert_eq!(
        blocked.state,
        DownloadState::Blocked,
        "{:?}",
        blocked.last_error
    );
    assert_eq!(
        hoster.calls.load(Ordering::SeqCst),
        2,
        "resolutions after two attempts"
    );

    // Attempt 3: the hoster serves the file again, to its end.
    server.stall_at.store(u64::MAX, Ordering::SeqCst);
    scheduler.resume(file.id).await.expect("resume");
    let done = until(&database, file.id, |file| {
        file.state == DownloadState::Completed
    })
    .await;
    assert_eq!(
        done.state,
        DownloadState::Completed,
        "{:?}",
        done.last_error
    );
    assert_eq!(
        hoster.calls.load(Ordering::SeqCst),
        3,
        "one resolution per attempt; the resume after the account failure resolved twice"
    );
    // What the file server was asked for: the whole file once in attempt 1, the rest from the
    // kept bytes in attempt 3, and the probes' single bytes.
    let seen = server.seen();
    let probes = seen
        .iter()
        .filter(|request| request.range.as_deref() == Some("bytes=0-0"))
        .count() as u64;
    assert_eq!(
        requested_bytes(&seen, server.size),
        server.size + (server.size - kept) + probes,
        "bytes asked for: {seen:?}"
    );
    scheduler.shutdown().await.expect("shutdown");
}

/// A pause, then the file server refuses the resumed transfer once with `403` — the reactive
/// refresh's case — and the retry runs to the end: one resolution per attempt, three in all.
/// The retry used to resolve twice: its fresh address was judged stale by the `403` that the
/// worker's copy of the `RetryWait` row still carried, so a hoster that counts a download per
/// link made counted the file once more on every such retry.
#[tokio::test]
async fn the_retry_after_a_refused_transfer_resolves_once() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_db::Database::open(directory.path().join("refused.sqlite3"))
        .await
        .expect("database");
    let server = FileServer::start(24 * MIB).await;
    server.stall_at.store(10 * MIB, Ordering::SeqCst);
    let scheduler = start(directory.path(), &database, 1).await;
    let hoster = install(&scheduler, &server);
    // The reactive refresh after a `403` is for a file with an account (or a captured link).
    let account = database
        .create_account(rd_db::NewAccount {
            provider: "countinghoster".to_owned(),
            label: "counting hoster account".to_owned(),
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
    let file = hoster_file(&scheduler, directory.path(), Some(account)).await;

    // Attempt 1: the body stops at 10 MiB, then a pause.
    let running = until(&database, file.id, |file| {
        file.committed_bytes.get() >= 8 * MIB
    })
    .await;
    assert!(running.committed_bytes.get() >= 8 * MIB, "{running:?}");
    scheduler.pause(file.id).await.expect("pause");
    let paused = until(&database, file.id, |file| {
        file.state == DownloadState::Paused
    })
    .await;
    assert_eq!(paused.state, DownloadState::Paused);
    let kept = paused.committed_bytes.get();

    // Attempt 2 is refused once on its chunk; the retry (attempt 3) runs to the end.
    server.stall_at.store(u64::MAX, Ordering::SeqCst);
    server.forbid_next_get.store(true, Ordering::SeqCst);
    scheduler.resume(file.id).await.expect("resume");
    let done = until(&database, file.id, |file| {
        file.state == DownloadState::Completed
    })
    .await;
    assert_eq!(
        done.state,
        DownloadState::Completed,
        "{:?}",
        done.last_error
    );
    let seen = server.seen();
    assert!(
        seen.iter().any(|request| request.method == "GET"
            && request.range.is_some()
            && !server.forbid_next_get.load(Ordering::SeqCst)),
        "the refused GET was not asked: {seen:?}"
    );
    assert_eq!(
        hoster.calls.load(Ordering::SeqCst),
        3,
        "one resolution per attempt; the retry after the 403 resolved twice"
    );
    let probes = seen
        .iter()
        .filter(|request| request.range.as_deref() == Some("bytes=0-0"))
        .count() as u64;
    // The refused GET asked for the rest once and got nothing; the retry asked for it again.
    assert_eq!(
        requested_bytes(&seen, server.size),
        server.size + 2 * (server.size - kept) + probes,
        "bytes asked for: {seen:?}"
    );
    scheduler.shutdown().await.expect("shutdown");
}
