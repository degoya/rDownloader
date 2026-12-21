//! The account's traffic in the log at the start and the end of a package (RD-1591-05).
//!
//! The real scheduler downloads a package of two files on one account from a local file server;
//! a resolver reports the account's traffic, which falls by each file's size. The log must carry
//! exactly two lines under `scheduler.account_traffic` -- the start and the end, with ids and
//! numbers only -- not one pair per file. A hoster that reports its used traffic too has it in
//! both lines beside what is left (RD-1600-05).

use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use rd_core::{AccountId, DownloadFile, DownloadId, DownloadState, Failure};
use rd_plugin_api::{AccountStatus, ResolveRequest, ResolvedDownload, Resolver, ResolverMetadata};
use rd_scheduler::{ACCOUNT_TRAFFIC_CODE, FileSpec, PackageSpec, SchedulerConfig, SchedulerHandle};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, SubscriberExt};
use url::Url;

mod common;
use common::row;

const HOSTER: &str = "traffic.test";
const SIZE: u64 = 64 * 1024;
const START_TRAFFIC: u64 = 10 * 1024 * 1024;

/// Answers every request with the whole file; `Connection: close`.
async fn file_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buffer = vec![0_u8; 8192];
                let mut read = 0;
                while !buffer[..read]
                    .windows(4)
                    .any(|window| window == b"\r\n\r\n")
                {
                    match stream.read(&mut buffer[read..]).await {
                        Ok(0) | Err(_) => return,
                        Ok(count) => read += count,
                    }
                }
                let head = String::from_utf8_lossy(&buffer[..read]).to_string();
                let _ = stream
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {SIZE}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n"
                        )
                        .as_bytes(),
                    )
                    .await;
                if !head.starts_with("HEAD") {
                    let _ = stream.write_all(&vec![7_u8; SIZE as usize]).await;
                }
                let _ = stream.shutdown().await;
            });
        }
    });
    port
}

struct TrafficHoster {
    metadata: ResolverMetadata,
    port: u16,
    left: Arc<AtomicU64>,
    checks: Arc<AtomicUsize>,
    /// Whether `check_account` reports the traffic used beside what is left (RD-1600-05).
    reports_used: bool,
}

#[async_trait]
impl Resolver for TrafficHoster {
    fn metadata(&self) -> &ResolverMetadata {
        &self.metadata
    }

    fn matches(&self, url: &Url) -> bool {
        url.host_str() == Some(HOSTER)
    }

    async fn check_account(&self, _account_id: AccountId) -> Result<AccountStatus, Failure> {
        self.checks.fetch_add(1, Ordering::SeqCst);
        Ok(AccountStatus {
            valid: true,
            premium: true,
            label: Vec::new(),
            traffic_left: rd_core::ByteCount::new(self.left.load(Ordering::SeqCst)).ok(),
            traffic_used: self
                .reports_used
                .then(|| START_TRAFFIC - self.left.load(Ordering::SeqCst))
                .and_then(|used| rd_core::ByteCount::new(used).ok()),
        })
    }

    async fn resolve(&self, request: ResolveRequest) -> Result<ResolvedDownload, Failure> {
        // The hoster bills a file when it makes the link.
        self.left.fetch_sub(SIZE, Ordering::SeqCst);
        let name = request.url.path().trim_start_matches('/').to_owned();
        Ok(ResolvedDownload {
            url: format!("http://127.0.0.1:{}/d/{name}", self.port)
                .parse()
                .expect("link"),
            file_name: Some(name),
            size: rd_core::ByteCount::new(SIZE).ok(),
            headers: Vec::new(),
            checksum: None,
            client: request.client,
        })
    }
}

/// The `scheduler.account_traffic` lines, as `(stage, bytes, every field name)`.
#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<Line>>>);

/// One line: its stage, its bytes, its used bytes and the names of all its fields.
type Line = (String, u64, Option<u64>, Vec<String>);

#[derive(Default)]
struct Fields {
    code: Option<String>,
    stage: Option<String>,
    bytes: Option<u64>,
    used_bytes: Option<u64>,
    names: Vec<String>,
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.names.push(field.name().to_owned());
        match field.name() {
            "code" => self.code = Some(value.to_owned()),
            "stage" => self.stage = Some(value.to_owned()),
            _ => {}
        }
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.names.push(field.name().to_owned());
        match field.name() {
            "bytes" => self.bytes = Some(value),
            "used_bytes" => self.used_bytes = Some(value),
            _ => {}
        }
    }

    fn record_debug(&mut self, field: &Field, _value: &dyn std::fmt::Debug) {
        self.names.push(field.name().to_owned());
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Lines {
    fn on_event(&self, event: &tracing::Event<'_>, _context: Context<'_, S>) {
        let mut fields = Fields::default();
        event.record(&mut fields);
        if fields.code.as_deref() == Some(ACCOUNT_TRAFFIC_CODE) {
            self.0.lock().expect("lines").push((
                fields.stage.unwrap_or_default(),
                fields.bytes.unwrap_or_default(),
                fields.used_bytes,
                fields.names,
            ));
        }
    }
}

async fn start(directory: &Path, database: &rd_db::Database) -> SchedulerHandle {
    let secrets = rd_secrets::SecretStore::open(directory.join("secrets"))
        .await
        .expect("secrets");
    SchedulerHandle::start(
        database.clone(),
        SchedulerConfig {
            max_active_files: 1,
            max_chunks_per_file: 1,
            ..SchedulerConfig::for_directory(directory.join("downloads"))
        },
        secrets,
        None,
        Vec::new(),
    )
    .await
    .expect("scheduler")
}

fn file(name: &str, account_id: Option<AccountId>) -> FileSpec {
    FileSpec {
        source: format!("https://{HOSTER}/{name}").parse().expect("url"),
        file_name: name.to_owned(),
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
    }
}

async fn package(
    scheduler: &SchedulerHandle,
    directory: &Path,
    files: Vec<FileSpec>,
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
    scheduler
        .enqueue_package(spec, files)
        .await
        .expect("enqueue")
        .1
}

async fn completed(database: &rd_db::Database, id: DownloadId) {
    for _ in 0..300 {
        if row(database, id).await.state == DownloadState::Completed {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{:?}", row(database, id).await);
}

/// Waits until `count` lines are in, at most 10 s (the snapshot runs in a task of its own).
async fn lines_until(lines: &Lines, count: usize) -> Vec<Line> {
    for _ in 0..200 {
        if lines.0.lock().expect("lines").len() >= count {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    lines.0.lock().expect("lines").clone()
}

/// Downloads a package of two files on one account and returns the traffic lines it logged and
/// the account checks it made, after a half second in which nothing more may come.
async fn two_file_package(reports_used: bool) -> (Vec<Line>, usize) {
    let lines = Lines::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(lines.clone()));
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_db::Database::open(directory.path().join("traffic.sqlite3"))
        .await
        .expect("database");
    let scheduler = start(directory.path(), &database).await;
    let left = Arc::new(AtomicU64::new(START_TRAFFIC));
    let checks = Arc::new(AtomicUsize::new(0));
    scheduler
        .resolvers()
        .install_for_tests(vec![Arc::new(TrafficHoster {
            metadata: ResolverMetadata {
                plugin_id: "019d0000-0000-7000-8000-000000159105"
                    .parse()
                    .expect("plugin id"),
                name: "traffic hoster".to_owned(),
                version: "1.0.0".to_owned(),
                provider_slug: "traffichoster".to_owned(),
                domains: vec![HOSTER.to_owned()],
                max_concurrent_downloads: 1,
                max_chunks_per_file: None,
                requires_account: false,
            },
            port: file_server().await,
            left: Arc::clone(&left),
            checks: Arc::clone(&checks),
            reports_used,
        }) as Arc<dyn Resolver>]);
    let account = database
        .create_account(rd_db::NewAccount {
            provider: "traffichoster".to_owned(),
            label: "traffic hoster account".to_owned(),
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

    let files = package(
        &scheduler,
        directory.path(),
        vec![
            file("one.bin", Some(account)),
            file("two.bin", Some(account)),
        ],
    )
    .await;
    for downloaded in &files {
        completed(&database, downloaded.id).await;
    }
    let seen = lines_until(&lines, 2).await;
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert_eq!(checks.load(Ordering::SeqCst), 2);
    // Nothing follows: one start and one end per package, not one per file.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(lines.0.lock().expect("lines").len(), 2);
    (seen, checks.load(Ordering::SeqCst))
}

#[tokio::test]
async fn a_package_on_an_account_logs_its_traffic_at_the_start_and_the_end() {
    let (seen, checks) = two_file_package(false).await;

    assert_eq!(seen[0].0, "package_start");
    assert_eq!(seen[1].0, "package_end");
    // The start may be read before or after the first link was made; the end after both.
    assert!(seen[0].1 >= START_TRAFFIC - SIZE, "{seen:?}");
    assert_eq!(seen[1].1, START_TRAFFIC - 2 * SIZE, "{seen:?}");
    for (_, _, used, names) in &seen {
        assert_eq!(
            *used, None,
            "a hoster that does not report its use has none in the line"
        );
        let mut names = names.clone();
        names.sort();
        assert_eq!(
            names,
            [
                "account_id",
                "bytes",
                "code",
                "message",
                "package_id",
                "stage"
            ],
            "only ids and numbers"
        );
    }
    assert_eq!(checks, 2);
}

/// RD-1600-05: both numbers in the start and the end line.
#[tokio::test]
async fn the_traffic_used_stands_beside_what_is_left_in_both_lines() {
    let (seen, checks) = two_file_package(true).await;

    assert_eq!(seen[0].0, "package_start");
    assert_eq!(seen[1].0, "package_end");
    for (_, left, used, _) in &seen {
        assert_eq!(*used, Some(START_TRAFFIC - left), "{seen:?}");
    }
    assert_eq!(seen[1].2, Some(2 * SIZE), "{seen:?}");
    // `used_bytes` is a number on the diagnostics allowlist (`rd_diagnostics::log_scrub`).
    for (_, _, _, names) in &seen {
        let mut names = names.clone();
        names.sort();
        assert_eq!(
            names,
            [
                "account_id",
                "bytes",
                "code",
                "message",
                "package_id",
                "stage",
                "used_bytes"
            ],
            "only ids and numbers"
        );
    }
    assert_eq!(checks, 2);
}
