//! The fixtures the scheduler's tests share (RD-1560-35), each once: the integration binaries
//! take this file as `mod common;`, the crate's own unit tests as `crate::common` (`lib.rs`
//! includes it under `cfg(test)` and names the crate `rd_scheduler` for it), so a scheduler
//! started for a test, a file on a silent source or a row read back is written here and nowhere
//! else.
#![allow(
    dead_code,
    reason = "shared by every test binary of the crate, and none uses every fixture"
)]

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use rd_core::{DownloadFile, DownloadId, DownloadKind, DownloadState, Failure, FailureKind};
use rd_files::StorageTarget;
use rd_scheduler::{FileSpec, PackageSpec, SchedulerConfig, SchedulerHandle};
use tokio::net::TcpListener;

/// A scheduler over `database` whose downloads go below `directory`, admitting at most
/// `max_active_files` transfers: `0` admits none, so a row moves only when the test moves it.
pub(crate) async fn start(
    directory: &Path,
    database: &rd_db::Database,
    max_active_files: usize,
) -> SchedulerHandle {
    let secrets = rd_secrets::SecretStore::open(directory.join("secrets"))
        .await
        .expect("secrets");
    SchedulerHandle::start(
        database.clone(),
        SchedulerConfig {
            max_active_files,
            ..SchedulerConfig::for_directory(directory.join("downloads"))
        },
        secrets,
        None,
        Vec::new(),
    )
    .await
    .expect("scheduler")
}

/// Accepts every connection and holds it open without a byte of answer.
pub(crate) async fn silent_listener() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            held.push(stream);
        }
    });
    port
}

/// One HTTP file on the local listener at `port`, enqueued in a package of its own.
pub(crate) async fn listener_file(
    scheduler: &SchedulerHandle,
    directory: &Path,
    port: u16,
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
        source: format!("http://127.0.0.1:{port}/{}.bin", DownloadId::new())
            .parse()
            .expect("url"),
        // One name per file: two files of the same name in one folder would collide.
        file_name: format!("{}.bin", DownloadId::new()),
        size: None,
        account_id: None,
        proxy_profile_id: None,
        auth_profile: rd_core::AuthProfileSelection::Auto,
        kind: DownloadKind::Http,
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

/// A file spec named `name` on an FTP source, of `kind`.
pub(crate) fn ftp_file(name: &str, kind: DownloadKind) -> FileSpec {
    FileSpec {
        source: format!("ftp://files.example/{name}").parse().expect("url"),
        file_name: name.to_owned(),
        size: None,
        account_id: None,
        proxy_profile_id: None,
        auth_profile: rd_core::AuthProfileSelection::default(),
        kind,
        media: None,
        remote_credential_id: None,
        replay: None,
        mirror_group: None,
        skipped: false,
        enrichment: Vec::new(),
        secret_fragment: None,
        source_set: None,
    }
}

/// The row of `id` as the database holds it now.
pub(crate) async fn row(database: &rd_db::Database, id: DownloadId) -> DownloadFile {
    database.get_download(id).await.expect("read").expect("row")
}

/// The state of `id` as the database holds it now.
pub(crate) async fn state(database: &rd_db::Database, id: DownloadId) -> DownloadState {
    database
        .get_download(id)
        .await
        .expect("read")
        .expect("row")
        .state
}

/// Waits for the dispatch pass, which runs twice a second, to have started `id`.
pub(crate) async fn until_started(database: &rd_db::Database, id: DownloadId) {
    for _ in 0..100 {
        if state(database, id).await != DownloadState::Queued {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{id} never started");
}

/// The fallback target every package outside a configured root lands on, with its path.
pub(crate) async fn fallback(scheduler: &SchedulerHandle) -> PathBuf {
    scheduler
        .capacity()
        .targets()
        .await
        .into_iter()
        .find(|(target, _)| *target == StorageTarget::Fallback)
        .map(|(_, path)| path)
        .expect("the download directory is a target")
}

/// A hoster's daily limit, without a time to retry after.
pub(crate) fn daily_limit() -> Failure {
    Failure::new(
        FailureKind::RateLimited {
            retry_after_seconds: None,
        },
        "daily limit reached",
    )
}

/// A transient failure without a time to retry after.
pub(crate) fn transient() -> FailureKind {
    FailureKind::Transient {
        retry_after_seconds: None,
    }
}
