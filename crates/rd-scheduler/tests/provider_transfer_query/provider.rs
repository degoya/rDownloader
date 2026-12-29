//! A provider that takes its account's credential in the address: the registry row, a resolver
//! that answers with an address without it, a TLS origin, and a scheduler over all three.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use async_trait::async_trait;
use rd_core::{AccountId, DownloadFile, DownloadId, DownloadState, Failure, FailureKind};
use rd_http::test_support::{Log, Reply, TestCa, entries, tls_service};
use rd_plugin_api::{AccountStatus, ResolveRequest, ResolvedDownload, Resolver, ResolverMetadata};
use rd_provider_registry::{
    CredentialKind, DynamicProvider, ProviderKind, ProviderSource, ProviderSpec, SecretFilledBy,
    SecretSlot, TransferAuth,
};
use rd_scheduler::{RuntimeSettings, SchedulerHandle};
use url::Url;

use crate::common;

/// Distinctive, and different once they are part of an address.
pub(crate) const USER: &str = "canary.person@x41.test";
pub(crate) const KEY: &str = "canary/key+7d2e=41 f";
const USER_ENCODED: &str = "canary.person%40x41.test";
const KEY_ENCODED: &str = "canary%2Fkey%2B7d2e%3D41+f";

const SLUG: &str = "fixture_query";
const HOSTER: &str = "hoster.test";

/// The two parameters as the provider has to get them.
pub(crate) fn carried() -> String {
    format!("userid={USER_ENCODED}&apikey={KEY_ENCODED}")
}

/// Everything that would give the credential away in a text that may name the account.
const TELLTALES: [&str; 6] = [
    KEY,
    KEY_ENCODED,
    "canary%2Fkey",
    USER_ENCODED,
    "userid=",
    "apikey=",
];

// -- the log ----------------------------------------------------------------------------------

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Everything this process logs, down to `TRACE` and from every library.
fn captured_log() -> &'static Captured {
    static LOG: OnceLock<Captured> = OnceLock::new();
    LOG.get_or_init(|| {
        let log = Captured::default();
        let writer = log.clone();
        let _ = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .try_init();
        log
    })
}

// -- the provider -----------------------------------------------------------------------------

fn register() {
    let rejected = rd_provider_registry::replace_dynamic(vec![DynamicProvider {
        plugin_id: format!("plugin-{SLUG}"),
        spec: ProviderSpec {
            slug: SLUG.to_owned(),
            display_name: SLUG.to_owned(),
            kind: ProviderKind::Hoster,
            credentials: CredentialKind::UsernamePassword,
            username_required: true,
            transfer_auth: TransferAuth::Query {
                username: "userid".to_owned(),
                secret: "apikey".to_owned(),
            },
            secrets: vec![SecretSlot {
                reference: format!("{SLUG}_secret"),
                domains: vec!["127.0.0.1".to_owned()], // the provider's host, not `localhost`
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
            plugin_id: Some(format!("plugin-{SLUG}")),
            plugin_version: Some("1.0.0".to_owned()),
        },
    }]);
    assert!(rejected.is_empty(), "{rejected:?}");
}

/// Turns `https://hoster.test/…` into the provider's one address for every file, without a
/// name for it and without the credential, as such a plugin does.
struct Unlocker {
    metadata: ResolverMetadata,
    port: u16,
}

#[async_trait]
impl Resolver for Unlocker {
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
        let mut address: Url = format!("https://127.0.0.1:{}/api/2/getfile.php", self.port)
            .parse()
            .expect("address");
        address
            .query_pairs_mut()
            .append_pair("link", request.url.as_str());
        Ok(ResolvedDownload {
            url: address,
            file_name: None,
            size: None,
            headers: Vec::new(),
            checksum: None,
            client: request.client,
        })
    }
}

/// One request as the origin decides on it: the host it was sent to, its path and query, the
/// whole head, and the origin's port.
pub(crate) struct Asked<'a> {
    pub(crate) host: &'a str,
    pub(crate) path: &'a str,
    pub(crate) head: &'a str,
    pub(crate) port: u16,
}

impl Asked<'_> {
    pub(crate) fn at_provider(&self) -> bool {
        self.host == "127.0.0.1"
    }
}

pub(crate) struct Fixture {
    pub(crate) scheduler: SchedulerHandle,
    pub(crate) database: rd_db::Database,
    directory: tempfile::TempDir,
    seen: Log,
    account: AccountId,
    port: u16,
}

impl Fixture {
    /// One listener under two names, `127.0.0.1` for the provider and `localhost` for a foreign
    /// host, answering as `answer` decides.
    pub(crate) async fn new(answer: impl Fn(&Asked<'_>) -> Reply + Send + Sync + 'static) -> Self {
        captured_log();
        register();
        let ca = TestCa::new();
        let (port, seen) = tls_service(ca.server(&["127.0.0.1", "localhost"]), move |head| {
            let host = head
                .lines()
                .find_map(|line| line.strip_prefix("host: "))
                .unwrap_or_default();
            let (name, port) = host.rsplit_once(':').unwrap_or((host, "0"));
            answer(&Asked {
                host: name,
                path: head.split(' ').nth(1).unwrap_or_default(),
                head,
                port: port.parse().unwrap_or(0),
            })
        })
        .await;
        let directory = tempfile::tempdir().expect("temporary directory");
        let database = rd_db::Database::open(directory.path().join("query.sqlite3"))
            .await
            .expect("database");
        // The scheduler of `start` opens the same vault.
        let secret_ref = rd_secrets::SecretStore::open(directory.path().join("secrets"))
            .await
            .expect("secrets")
            .put_string(KEY.to_owned())
            .await
            .expect("vault");
        let account = database
            .create_account(rd_db::NewAccount {
                provider: SLUG.to_owned(),
                label: "Test".to_owned(),
                username: Some(USER.to_owned()),
                credential_mode: None,
                secret_ref: Some(secret_ref),
                cookie_ref: None,
                proxy_profile_id: None,
                enabled: true,
            })
            .await
            .expect("account")
            .id;
        let scheduler = common::start(directory.path(), &database, 2).await;
        scheduler
            .update_runtime_settings(RuntimeSettings {
                custom_ca_pem: Some(ca.pem.clone()),
                max_retries: 0,
                ..RuntimeSettings::default()
            })
            .await
            .expect("trust the fixture CA");
        let resolver: Arc<dyn Resolver> = Arc::new(Unlocker {
            metadata: ResolverMetadata {
                plugin_id: "019d0000-0000-7000-8000-000000163008"
                    .parse()
                    .expect("plugin id"),
                name: "query fixture".to_owned(),
                version: "1.0.0".to_owned(),
                provider_slug: SLUG.to_owned(),
                domains: vec![HOSTER.to_owned()],
                max_concurrent_downloads: 1,
                max_chunks_per_file: None,
                requires_account: true,
            },
            port,
        });
        scheduler.resolvers().install_for_tests(vec![resolver]);
        Self {
            scheduler,
            database,
            directory,
            seen,
            account,
            port,
        }
    }

    /// Queues `https://hoster.test/<link>` through the account under `name`.
    pub(crate) async fn enqueue(&self, link: &str, name: &str) -> DownloadId {
        self.enqueue_address(&format!("https://{HOSTER}/{link}"), name)
            .await
    }

    /// Queues `path` on the provider's own host through the account under `name`: an address
    /// no plugin takes.
    pub(crate) async fn enqueue_unresolved(&self, path: &str, name: &str) -> DownloadId {
        self.enqueue_address(&format!("https://127.0.0.1:{}/{path}", self.port), name)
            .await
    }

    async fn enqueue_address(&self, address: &str, name: &str) -> DownloadId {
        let source: Url = address.parse().expect("source");
        let file = rd_scheduler::FileSpec {
            source,
            account_id: Some(self.account),
            ..common::ftp_file(name, rd_core::DownloadKind::Http)
        };
        let package = rd_scheduler::PackageSpec {
            name: "Transfer".to_owned(),
            destination: self.directory.path().join("storage"),
            category_id: None,
            priority: Some(rd_core::DownloadPriority::default()),
            password: None,
            start_paused: false,
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        };
        let (_, files) = self
            .scheduler
            .enqueue_package(package, vec![file])
            .await
            .expect("enqueue");
        files.first().expect("one file").id
    }

    /// Waits until `done` holds for the row, at most 30 s, and answers it.
    pub(crate) async fn until(
        &self,
        id: DownloadId,
        what: &str,
        done: impl Fn(&DownloadFile) -> bool,
    ) -> DownloadFile {
        for _ in 0..600 {
            let row = common::row(&self.database, id).await;
            if done(&row) {
                return row;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let row = common::row(&self.database, id).await;
        panic!("never {what}: {:?}, {:?}", row.state, row.last_error);
    }

    pub(crate) async fn completed(&self, id: DownloadId) -> DownloadFile {
        self.until(id, "completed", |row| row.state == DownloadState::Completed)
            .await
    }

    pub(crate) async fn failed(&self, id: DownloadId) -> Failure {
        self.until(id, "failed", |row| row.last_error.is_some())
            .await
            .last_error
            .expect("a failure")
    }

    /// The finished file on disk.
    pub(crate) fn finished(&self, name: &str) -> Vec<u8> {
        let path = self.directory.path().join("storage/Transfer").join(name);
        std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
    }

    /// Every file below the test's directory but the vault, with its content.
    pub(crate) fn on_disk(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let vault = self.directory.path().join("secrets");
        let mut open = vec![self.directory.path().to_path_buf()];
        let mut found = Vec::new();
        while let Some(folder) = open.pop() {
            for entry in std::fs::read_dir(&folder).expect("folder").flatten() {
                let path = entry.path();
                if path == vault {
                    continue;
                }
                if path.is_dir() {
                    open.push(path);
                } else if let Ok(bytes) = std::fs::read(&path) {
                    found.push((path, bytes));
                }
            }
        }
        found
    }

    /// The heads of the requests sent to `host`.
    pub(crate) fn requests_to(&self, host: &str) -> Vec<String> {
        let line = format!("host: {host}:");
        entries(&self.seen)
            .into_iter()
            .filter(|head| head.contains(&line))
            .collect()
    }

    /// The credential stands nowhere but in the vault and in the requests to the provider: not
    /// in the log, the row, the database files, the part files or the downloads. The account's
    /// own row holds the user name as it was typed in, so in the files it counts encoded.
    pub(crate) async fn assert_nowhere(&self, id: DownloadId) {
        let row = common::row(&self.database, id).await;
        let row = format!(
            "{row:?} {}",
            serde_json::to_string(&row).expect("the row as the API gives it")
        );
        let log = captured_log().0.lock().expect("log").clone();
        let log = String::from_utf8_lossy(&log).into_owned();
        assert!(log.contains("download_id"), "nothing was recorded");
        for telltale in TELLTALES.into_iter().chain([USER]) {
            assert!(!row.contains(telltale), "{telltale:?} in the row: {row}");
            if let Some(line) = log.lines().find(|line| line.contains(telltale)) {
                panic!("{telltale:?} in the log: {line}");
            }
        }
        let files = self.on_disk();
        assert!(
            files
                .iter()
                .any(|(path, _)| path.ends_with("query.sqlite3"))
        );
        for (path, bytes) in files {
            for telltale in TELLTALES {
                assert!(
                    !holds(&bytes, telltale.as_bytes()),
                    "{telltale:?} in {}",
                    path.display()
                );
            }
        }
    }
}

pub(crate) fn holds(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|window| window == needle)
}
