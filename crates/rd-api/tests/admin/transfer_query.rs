//! RD-1630-08 — an account whose provider takes the credential in the address: neither the user
//! name nor the key comes back out of the service, after a download that worked, one whose
//! provider could not be reached, one it kept waiting and one it refused.
//!
//! The failures matter most: the text of the HTTP library's errors names the whole address, and
//! the refusing provider repeats it. All four run side by side through the harness's scheduler
//! against real TLS origins. Then every place that hands something out is searched for both
//! values, as they are and percent-encoded: the REST reads, the MCP tools, the history and its
//! export, the event stream, the captured log, each entry of a diagnostic bundle, the rows of
//! the database and its files. The account's own row and its answers show the user name, which
//! is what they are for; there only the key counts.

use crate::{
    canaries::{
        bundle,
        support::{Scan, call_tool, contains, data_directory, drain, listen, mcp_session, rest},
    },
    common::{self, Harness},
};

use std::{path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use rd_core::{AccountId, DownloadFile, DownloadId, DownloadState, Failure, FailureKind};
use rd_diagnostics::capture::{CaptureStats, LogCaptureLayer, LogStream};
use rd_http::test_support::{Log, Reply, TestCa, entries, listen as bind, tls_service};
use rd_plugin_api::{AccountStatus, ResolveRequest, ResolvedDownload, Resolver, ResolverMetadata};
use rd_provider_registry::{
    CredentialKind, DynamicProvider, ProviderKind, ProviderSource, ProviderSpec, SecretFilledBy,
    SecretSlot, TransferAuth,
};
use sqlx::Row;
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, registry};

const USER: &str = "canary.person@x41.test";
const KEY: &str = "canary/key+7d2e=41 f";
const USER_ENCODED: &str = "canary.person%40x41.test";
const KEY_ENCODED: &str = "canary%2Fkey%2B7d2e%3D41+f";
const PAYLOAD: &[u8] = b"the file itself, all of it";

/// What must stand nowhere at all: the key in each spelling, and the user name as it stands in
/// an address.
const NOWHERE: [&str; 6] = [
    KEY,
    KEY_ENCODED,
    "canary%2Fkey",
    "canary/key",
    USER_ENCODED,
    "apikey=",
];

/// See the canary run: a debug line carrying a credential is a leak too.
const LOG_FILTER: &str = "rdownloader=debug,rd_=debug";

const PLACES: &[&str] = &[
    "/api/v1/downloads",
    "/api/v1/packages",
    "/api/v1/history?limit=100",
    "/api/v1/history/export?format=csv",
    "/api/v1/history/export?format=ndjson",
    "/api/v1/diagnostics/logs?limit=500",
    "/api/v1/diagnostics/logs/export",
    "/api/v1/audit/records?limit=500",
    "/api/v1/providers",
    "/api/v1/settings",
];

const TOOLS: &[(&str, &str)] = &[
    ("list_downloads", "{}"),
    ("list_packages", "{}"),
    ("list_download_history", "{}"),
    ("get_status_summary", "{}"),
    ("list_log_records", r#"{"limit": 500}"#),
    ("list_configuration", r#"{"section": "providers"}"#),
];

/// A thread of its own with room to spare, as the canary run has.
#[test]
fn a_credential_in_the_address_comes_back_out_nowhere() {
    let run = std::thread::Builder::new()
        .name("transfer-query".to_owned())
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime")
                .block_on(the_run());
        })
        .expect("the thread");
    if let Err(panic) = run.join() {
        std::panic::resume_unwind(panic);
    }
}

async fn the_run() {
    data_directory();
    let (layer, mut stream) = LogCaptureLayer::with_stats(Arc::new(CaptureStats::default()));
    let _capture =
        tracing::subscriber::set_default(registry().with(EnvFilter::new(LOG_FILTER)).with(layer));
    let mut lines = Vec::new();
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let router = &harness.router;
    let (heard, listener) = listen(router).await;
    register();
    harness
        .scheduler
        .resolvers()
        .install_for_tests(vec![Arc::new(SameAddress::new())]);
    let ca = TestCa::new();
    let (port, seen) = provider(&ca).await;
    harness
        .scheduler
        .update_runtime_settings(rd_scheduler::RuntimeSettings {
            custom_ca_pem: Some(ca.pem.clone()),
            max_retries: 0,
            ..rd_scheduler::RuntimeSettings::default()
        })
        .await
        .expect("trust the fixture CA");

    let rows = run_downloads(&harness, directory.path(), port, &mut stream, &mut lines).await;
    assert_outcomes(&rows);
    let carried = format!("userid={USER_ENCODED}&apikey={KEY_ENCODED}");
    for host in ["host: 127.0.0.1", "host: localhost"] {
        assert!(
            entries(&seen)
                .iter()
                .any(|head| head.contains(host) && head.contains(&carried)),
            "the credential was never in play at {host}: {:?}",
            entries(&seen)
        );
    }

    let mut scan = Scan::default();
    bundle(router, &mut scan).await;
    read_places(router, &rows, &mut scan).await;
    listener.abort();
    let events = heard.lock().expect("stream").clone();
    assert!(!events.is_empty(), "the stream said nothing");
    scan.record("event stream", events);
    drain(&mut stream, &harness.database, &mut lines).await;
    assert!(contains(&lines, b"download"), "the capture took nothing");
    scan.record("log capture", lines);
    dump_rows(&harness, &mut scan).await;

    let (status, accounts) = rest(router, "GET", "/api/v1/accounts", None).await;
    assert!(status.is_success());
    assert!(contains(&accounts, USER.as_bytes()), "the account shows it");
    let mut without_user = Scan::default();
    without_user.record("GET /api/v1/accounts", accounts);
    let account_tool = r#"{"section": "accounts"}"#;
    let session = mcp_session(router).await;
    let (answered, bytes) =
        call_tool(router, &session, 90, "list_configuration", account_tool).await;
    assert!(answered);
    without_user.record("mcp list_configuration accounts", bytes);
    read_files(directory.path(), &mut without_user);

    let mut leaks = found(&scan, &[&NOWHERE[..], &[USER]].concat());
    leaks.extend(found(&without_user, &NOWHERE));
    assert!(leaks.is_empty(), "{}", leaks.join("\n"));
}

fn found(scan: &Scan, telltales: &[&str]) -> Vec<String> {
    let mut found = Vec::new();
    for (place, bytes) in &scan.0 {
        for telltale in telltales {
            if contains(bytes, telltale.as_bytes()) {
                found.push(format!("{telltale:?} in {place}"));
            }
        }
    }
    found
}

fn register() {
    let rejected = rd_provider_registry::replace_dynamic(vec![DynamicProvider {
        plugin_id: "plugin-query-canary".to_owned(),
        spec: ProviderSpec {
            slug: "querycanary".to_owned(),
            display_name: "Query fixture".to_owned(),
            kind: ProviderKind::Hoster,
            credentials: CredentialKind::UsernamePassword,
            username_required: true,
            transfer_auth: TransferAuth::Query {
                username: "userid".to_owned(),
                secret: "apikey".to_owned(),
            },
            secrets: vec![SecretSlot {
                reference: "querycanary_secret".to_owned(),
                domains: vec!["127.0.0.1".to_owned()],
                mode: None,
                filled_by: SecretFilledBy::Person,
                requests_per_second: None,
            }],
            request_domains: vec!["127.0.0.1".to_owned()],
            session_token: None,
            cookie_scope: None,
            match_hosts: Vec::new(),
            host_aliases: Vec::new(),
            source: ProviderSource::Plugin,
            plugin_id: Some("plugin-query-canary".to_owned()),
            plugin_version: Some("1.0.0".to_owned()),
        },
    }]);
    assert!(rejected.is_empty(), "{rejected:?}");
}

/// The provider's resolver: the credential goes to an address the account's plugin gave, and
/// this one answers every link with the link itself.
struct SameAddress(ResolverMetadata);

impl SameAddress {
    fn new() -> Self {
        Self(ResolverMetadata {
            plugin_id: "019d0000-0000-7000-8000-000000164005"
                .parse()
                .expect("plugin id"),
            name: "query canary".to_owned(),
            version: "1.0.0".to_owned(),
            provider_slug: "querycanary".to_owned(),
            domains: Vec::new(),
            max_concurrent_downloads: 4,
            max_chunks_per_file: None,
            requires_account: true,
        })
    }
}

#[async_trait]
impl Resolver for SameAddress {
    fn metadata(&self) -> &ResolverMetadata {
        &self.0
    }

    fn matches(&self, _url: &url::Url) -> bool {
        true
    }

    async fn check_account(&self, _account_id: AccountId) -> Result<AccountStatus, Failure> {
        Err(Failure::new(FailureKind::Permanent, "not asked here"))
    }

    async fn resolve(&self, request: ResolveRequest) -> Result<ResolvedDownload, Failure> {
        Ok(ResolvedDownload {
            url: request.url,
            file_name: None,
            size: None,
            headers: Vec::new(),
            checksum: None,
            client: request.client,
        })
    }
}

/// Serves `link=file` from a foreign host it redirects to, with the credential written into that
/// address, as Premium.to is reported to do, and refuses `link=refused` with an
/// answer that repeats the request, in its body and in its headers.
async fn provider(ca: &TestCa) -> (u16, Log) {
    tls_service(ca.server(&["127.0.0.1", "localhost"]), |head| {
        let path = head.split(' ').nth(1).unwrap_or_default();
        let host = head
            .lines()
            .find_map(|line| line.strip_prefix("host: "))
            .unwrap_or_default();
        if path.contains("link=refused") {
            let body = format!(r#"{{"code":402,"message":"{USER} {KEY} {path}"}}"#);
            let headers = [("content-type", "application/json"), ("etag", path)];
            return Reply::http("200 OK", &headers, body.as_bytes());
        }
        match host.strip_prefix("127.0.0.1:") {
            Some(port) => {
                let written = format!("userid={USER_ENCODED}&apikey={KEY_ENCODED}");
                let away = format!("https://localhost:{port}/dl/file.bin?{written}");
                Reply::http("302 Found", &[("location", &away)], b"")
            }
            None => Reply::file(head, PAYLOAD),
        }
    })
    .await
}

/// The four downloads, side by side, to their ends: finished, refused, a closed port, and a
/// server that takes the connection and never says a word, which the client gives up on after
/// its connection timeout.
async fn run_downloads(
    harness: &Harness,
    directory: &Path,
    port: u16,
    stream: &mut LogStream,
    lines: &mut Vec<u8>,
) -> [DownloadFile; 4] {
    let (closed, closed_port) = bind().await;
    drop(closed);
    // Bound and never accepted: the connection stands, and the handshake gets no answer.
    let (_silent, silent_port) = bind().await;
    let secret = harness
        .secrets
        .put_string(KEY.to_owned())
        .await
        .expect("vault");
    let account = harness
        .database
        .create_account(rd_db::NewAccount {
            provider: "querycanary".to_owned(),
            label: "Query account".to_owned(),
            username: Some(USER.to_owned()),
            credential_mode: None,
            secret_ref: Some(secret),
            cookie_ref: None,
            proxy_profile_id: None,
            enabled: true,
        })
        .await
        .expect("account");
    let targets = [
        (port, "file"),
        (port, "refused"),
        (closed_port, "closed"),
        (silent_port, "silent"),
    ];
    let mut ids = Vec::new();
    for (port, link) in targets {
        let source = format!("https://127.0.0.1:{port}/getfile.php?link={link}");
        let id = enqueue(harness, directory, account.id, &source, link).await;
        ids.push(id);
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        drain(stream, &harness.database, lines).await;
        let mut rows = Vec::new();
        for id in &ids {
            let row = harness.database.get_download(*id).await.expect("read");
            rows.push(row.expect("row"));
        }
        let ended =
            |row: &DownloadFile| row.state == DownloadState::Completed || row.last_error.is_some();
        if rows.iter().all(ended) {
            return rows.try_into().expect("four rows");
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "not all ended: {:?}",
            rows.iter().map(|row| row.state).collect::<Vec<_>>()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn enqueue(
    harness: &Harness,
    directory: &Path,
    account: rd_core::AccountId,
    source: &str,
    name: &str,
) -> DownloadId {
    let package = rd_scheduler::PackageSpec {
        name: format!("package {name}"),
        destination: directory.join("storage"),
        category_id: None,
        priority: Some(rd_core::DownloadPriority::default()),
        password: None,
        start_paused: false,
        postprocess_level: None,
        script: None,
        enrichment: Vec::new(),
    };
    let file = rd_scheduler::FileSpec {
        source: source.parse().expect("source"),
        file_name: format!("{name}.bin"),
        size: None,
        account_id: Some(account),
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
    };
    let (_, files) = harness
        .scheduler
        .enqueue_package(package, vec![file])
        .await
        .expect("enqueue");
    files.first().expect("one file").id
}

fn assert_outcomes(rows: &[DownloadFile; 4]) {
    let [file, refused, closed, silent] = rows;
    assert_eq!(
        file.state,
        DownloadState::Completed,
        "{:?}",
        file.last_error
    );
    let code = |row: &DownloadFile| row.last_error.as_ref().and_then(|error| error.code.clone());
    assert_eq!(
        code(refused).as_deref(),
        Some("download.provider.host_unsupported")
    );
    for row in [closed, silent] {
        assert_eq!(code(row).as_deref(), Some("download.network_failed"));
    }
}

async fn read_places(router: &axum::Router, rows: &[DownloadFile; 4], scan: &mut Scan) {
    let single = rows
        .iter()
        .map(|row| format!("/api/v1/downloads/{}", row.id));
    for uri in PLACES.iter().map(|uri| (*uri).to_owned()).chain(single) {
        let (status, bytes) = rest(router, "GET", &uri, None).await;
        assert!(status.is_success(), "GET {uri}: {status}");
        scan.record(format!("GET {uri}"), bytes);
    }
    // The failed rows are on show, or their failures were not searched.
    assert!(scan.shows("GET /api/v1/downloads", "download.network_failed"));
    let session = mcp_session(router).await;
    let single: Vec<(&str, String)> = rows
        .iter()
        .map(|row| ("get_download", format!(r#"{{"id": "{}"}}"#, row.id)))
        .collect();
    let tools = TOOLS
        .iter()
        .map(|(tool, arguments)| (*tool, (*arguments).to_owned()))
        .chain(single);
    for (index, (tool, arguments)) in tools.enumerate() {
        let (answered, bytes) = call_tool(router, &session, index, tool, &arguments).await;
        assert!(
            answered,
            "{tool} {arguments}: {}",
            String::from_utf8_lossy(&bytes)
        );
        scan.record(format!("mcp {tool} {arguments}"), bytes);
    }
}

/// Every row of every table but the accounts', a blob as its hexadecimal text and as it is.
async fn dump_rows(harness: &Harness, scan: &mut Scan) {
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}", harness.database_path.display()))
        .await
        .expect("database");
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table'")
            .fetch_all(&pool)
            .await
            .expect("tables");
    assert!(tables.iter().any(|table| table == "downloads"));
    for table in tables.iter().filter(|table| *table != "accounts") {
        let statement = format!("SELECT * FROM \"{table}\"");
        let rows = sqlx::query(sqlx::AssertSqlSafe(statement))
            .fetch_all(&pool)
            .await
            .unwrap_or_else(|error| panic!("{table}: {error}"));
        let mut content = Vec::new();
        for row in &rows {
            for column in 0..row.len() {
                // Unchecked: SQLite hands every kind of value out as its bytes.
                if let Ok(Some(bytes)) = row.try_get_unchecked::<Option<Vec<u8>>, _>(column) {
                    content.extend(bytes);
                    content.push(b'\n');
                }
            }
        }
        scan.record(format!("table {table}"), content);
    }
    pool.close().await;
}

/// The database files with their journal, the part files and the finished file; the vault, which
/// is where the key belongs, is not one of the places.
fn read_files(directory: &Path, scan: &mut Scan) {
    let vault = directory.join("secrets");
    let mut open = vec![directory.to_path_buf()];
    while let Some(folder) = open.pop() {
        for entry in std::fs::read_dir(&folder).expect("folder").flatten() {
            let path = entry.path();
            if path.is_dir() && path != vault {
                open.push(path);
            } else if path.is_file()
                && let Ok(bytes) = std::fs::read(&path)
            {
                scan.record(format!("file {}", path.display()), bytes);
            }
        }
    }
    assert!(scan.shows("file ", "SQLite format 3"), "no database file");
}
