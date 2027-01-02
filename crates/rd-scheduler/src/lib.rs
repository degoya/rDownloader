//! Persistent queue scheduler.

#![warn(unreachable_pub)]

mod account_choice;
mod account_connections;
mod account_links;
mod account_route;
mod account_traffic;
mod active;
mod auto_retry;
#[cfg(test)]
mod auto_retry_tests;
mod bandwidth;
mod block;
mod capacity;
mod capacity_probe;
#[cfg(test)]
mod capacity_probe_tests;
mod checks;
#[cfg(test)]
mod checks_tests;
mod collision;
#[cfg(test)]
mod collision_skip_tests;
#[cfg(test)]
mod collision_tests;
// The fixtures the unit tests share with the integration binaries, written once (RD-1560-35);
// the file names the crate `rd_scheduler`, as an integration binary sees it.
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;
#[cfg(test)]
extern crate self as rd_scheduler;
mod connections;
mod content_index;
mod control;
mod dispatch;
#[cfg(test)]
mod dispatch_order_tests;
#[cfg(test)]
mod dispatch_reads_tests;
#[cfg(test)]
mod dispatch_routes_tests;
#[cfg(test)]
mod dispatch_selection_tests;
#[cfg(test)]
mod dispatch_tests;
mod download_window;
mod drives;
mod enqueue;
mod enqueue_names;
mod failures;
mod finish;
mod holds;
mod host_holds;
mod host_wait;
mod hostblock;
pub mod hoster_catalogue;
mod hoster_speed;
mod hoster_tries;
#[cfg(test)]
mod kept_progress_tests;
#[cfg(test)]
mod mirror_fallback_tests;
#[cfg(test)]
mod mirror_removal_tests;
pub mod mirrors;
mod move_holds;
mod move_turns;
mod naming;
mod network;
mod pace;
mod package_traffic;
mod part_progress;
#[cfg(test)]
mod part_progress_tests;
#[cfg(test)]
mod pattern_server;
mod places;
#[cfg(test)]
mod places_tests;
mod plugin_chunks;
mod profile_boundary;
mod promised;
mod provider;
mod queue_pause;
mod queue_reads;
mod rates;
mod reconnect_pauses;
mod replay;
mod resolve_log;
mod resolve_now;
mod retry;
#[cfg(test)]
mod retry_progress_tests;
#[cfg(test)]
mod run_guard_tests;
mod runner;
#[cfg(test)]
mod runner_name_tests;
mod set_folder;
#[cfg(test)]
mod set_folder_tests;
mod settings;
mod start;
mod stop_mark;
mod tool_network;
mod tool_proxy;
mod transfer_network;
mod worker;

pub use account_choice::AccountPick;
pub use account_route::AccountWait;
pub use account_traffic::{AccountTrafficHold, TRAFFIC_CHECK_INTERVAL_MINUTES};
pub use package_traffic::ACCOUNT_TRAFFIC_CODE;
pub use places::{FolderTurn, LateName, LatePlace, SetFile};
pub use profile_boundary::ProfileBoundary;
pub use rd_http::AccountConnectionsReport;
pub use rd_http::SlowReason;
pub use resolve_now::ResolvedNow;
pub use worker::{NetworkClient, ProviderCredential};

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    },
};

use rd_core::{PluginId, ProxyProfileId};
use rd_db::Database;
use rd_http::{ClientPool, HostLimits, SharedNetworkDefaults};
use tokio::sync::{Mutex, Semaphore};
use tokio_util::sync::CancellationToken;
use url::Url;

use active::ActiveState;
pub use bandwidth::{BandwidthService, BandwidthStatus};
pub use block::BlockReason;
pub use connections::{LiveConnections, ServerConnections};
pub use content_index::ContentIndexCheck;
pub use control::{NzbDropped, PackageNotFailed, PackageReset};
pub use enqueue::{FileSpec, PackageSpec, ReplaySpec, SecretFragmentSpec};
pub use holds::HoldSource;
pub use queue_pause::{PauseReason, QueuePause, pausable};
pub use rates::estimate_seconds;
pub use runner::{ExternalRunner, HTTP_REUSE, RunLimits, RunOutcome};
pub use tool_network::{ToolNetwork, ToolNetworkSource, proxy_auth_failed, unsupported_by_tool};
pub use tool_proxy::ToolProxy;
pub use transfer_network::TransferNetwork;

/// Runtime defaults for queue execution.
#[derive(Clone, Debug)]
pub struct SchedulerConfig {
    pub downloads_directory: PathBuf,
    pub max_active_files: usize,
    pub max_chunks_per_file: usize,
    /// Simultaneous connections one host may see from every transfer together.
    pub max_connections_per_host: usize,
    /// Files an external runner works on at once until the runtime settings say otherwise;
    /// `0` is the runner's own choice (RD-130-22). Here as well as there because the first
    /// dispatch pass runs the moment the scheduler starts.
    pub external_parallel_files: usize,
    pub speed_limit_bytes_per_second: Option<u64>,
    /// Free-space policy shared with every runner and the REST layer.
    pub capacity: rd_files::CapacityService,
    /// Bandwidth profiles, scoped limits and traffic budgets.
    pub bandwidth: bandwidth::BandwidthService,
    /// Proxy, custom CA and TLS generation shared with the HTTP client pool.
    ///
    /// Injectable because a transport that builds its own connections has to share these,
    /// and its service is constructed *before* the scheduler it is registered with.
    pub network_defaults: SharedNetworkDefaults,
    /// Raised by the post-processing service while a package is being processed.
    pub postprocess_hold: rd_core::PostprocessHold,
    /// The address the service's own API listens on. A mirror a Metalink names may never point
    /// at it, even where the person's own network is otherwise allowed (RD-150-03).
    pub own_address: Option<std::net::SocketAddr>,
    /// What the outside world calls this service (the setting `external_url`): behind a
    /// reverse proxy on this machine its port reaches the service too (RD-1420-01).
    pub external_url: Option<url::Url>,
}

/// Package-level queue attributes chosen at enqueue time.
#[derive(Clone, Copy, Debug, Default)]
pub struct PackageOptions {
    pub category_id: Option<rd_core::CategoryId>,
    /// The priority somebody chose; `None` inherits the category's default (RD-1590-06).
    pub priority: Option<rd_core::DownloadPriority>,
    /// Write the file paused instead of queued, in the same row write, so the dispatcher
    /// cannot start it before a later pause would land (API-09).
    pub paused: bool,
    /// `Some(local_network)` when somebody other than the person chose the address — a tool
    /// an agent drives (RD-1190-18): the download is written with its address as its one source
    /// row, so the transfer keeps to the address rule (RD-150-03). `None` for the person's own.
    pub address_reach: Option<bool>,
    /// The request named the account by hand: the file keeps it at every start instead of
    /// being given the first free account that covers its hoster (RD-1540-01).
    pub fixed_account: bool,
}

/// Settings that can be changed without restarting active transfers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeSettings {
    pub max_active_files: usize,
    pub max_chunks_per_file: usize,
    /// Simultaneous connections one host may see across every running transfer; `0` lifts
    /// the limit. Hosters answer an unbounded burst with throttling rather than bytes.
    pub max_connections_per_host: usize,
    /// Connections one external file runner may hold (NNTP); `0` leaves it to the
    /// transport's own server limits (RD-108-25).
    pub external_connections_per_file: usize,
    /// Files an external runner works on at once (NNTP); `0` lets the runner size it by
    /// its own load (RD-130-22), at most [`MAX_EXTERNAL_PARALLEL_FILES`].
    pub external_parallel_files: usize,
    pub speed_limit_bytes_per_second: Option<u64>,
    /// The hand-set upload limit (RD-150-15); like the download one it stays in force through
    /// every profile switch, and the stricter of it and the profile's wins.
    pub upload_limit_bytes_per_second: Option<u64>,
    pub generate_sha256: bool,
    pub global_proxy_profile_id: Option<ProxyProfileId>,
    pub custom_ca_pem: Option<String>,
    /// Retries per file before a retryable failure becomes final.
    pub max_retries: u32,
    /// Attempts of the retry's middle stage after the fast ones, at most
    /// [`MAX_RETRY_MIDDLE_ATTEMPTS`] (RD-1340-01).
    pub retry_middle_attempts: u32,
    /// The retry's long wait after the middle stage, [`MIN_RETRY_LONG_WAIT_MINUTES`] to
    /// [`MAX_RETRY_LONG_WAIT_MINUTES`] minutes.
    pub retry_long_wait_minutes: u32,
    /// Hold new downloads while a package is post-processing.
    pub pause_during_postprocess: bool,
    /// Package by package (RD-1410-01): a file that takes a counted place starts only while no
    /// package ahead of its own still has a waiting file.
    pub sequential_packages: bool,
    /// Replace a connection once that became far slower than it was (RD-1710-03).
    pub replace_slow_connections: bool,
    /// Put failed downloads whose failure may pass later back into the queue (RD-191-12).
    pub auto_retry_failed: bool,
    /// Hours between a failure and its automatic retry, [`MIN_AUTO_RETRY_INTERVAL_HOURS`] to
    /// [`MAX_AUTO_RETRY_INTERVAL_HOURS`].
    pub auto_retry_interval_hours: u32,
    /// Automatic retry rounds per download, at most [`MAX_AUTO_RETRY_ROUNDS`]; `0` is no limit.
    pub auto_retry_max_rounds: u32,
    /// Transfer kinds switched off entirely. A queued job of such a kind is blocked with a
    /// reason rather than left waiting, and intake refuses new ones.
    pub disabled_kinds: Vec<rd_core::DownloadKind>,
    /// What an account's used-up traffic does to the queue (RD-1190-14).
    pub account_traffic_action: rd_core::AccountTrafficAction,
    /// The same, per account, where it differs from `account_traffic_action`.
    pub account_traffic_overrides:
        std::collections::BTreeMap<rd_core::AccountId, rd_core::AccountTrafficAction>,
    /// Per hoster, the accounts its links are offered to first, in order (RD-1540-03).
    pub multihoster_host_order: std::collections::BTreeMap<String, Vec<rd_core::AccountId>>,
}

/// Default retries per file: the five fast ones, the middle stage's three and three long waits
/// (RD-1340-01).
pub const DEFAULT_MAX_RETRIES: u32 = 11;
/// The most files an external runner may be told to work on at once. Why eight is the
/// runner's to say: `rd_usenet::parallel::MAX_PARALLEL_FILES` carries the reasoning.
pub const MAX_EXTERNAL_PARALLEL_FILES: usize = 8;
pub use auto_retry::{
    DEFAULT_AUTO_RETRY_INTERVAL_HOURS, DEFAULT_AUTO_RETRY_MAX_ROUNDS,
    MAX_AUTO_RETRY_INTERVAL_HOURS, MAX_AUTO_RETRY_ROUNDS, MIN_AUTO_RETRY_INTERVAL_HOURS,
};
/// The per-host connection bounds, re-exported for the callers that configure them. The binary
/// wires the service through this crate and does not link `rd-http` itself.
pub use rd_http::{DEFAULT_CONNECTIONS_PER_HOST, MAX_CONNECTIONS_PER_HOST};
pub use retry::{
    DEFAULT_RATE_LIMIT_WAIT, DEFAULT_RETRY_LONG_WAIT_MINUTES, DEFAULT_RETRY_MIDDLE_ATTEMPTS,
    LIMIT_WAITS_EXHAUSTED_CODE, MAX_CONFIGURABLE_RETRIES, MAX_LIMIT_WAITS,
    MAX_RETRY_LONG_WAIT_MINUTES, MAX_RETRY_MIDDLE_ATTEMPTS, MIN_RETRY_LONG_WAIT_MINUTES,
};

impl Default for RuntimeSettings {
    fn default() -> Self {
        Self {
            max_retries: DEFAULT_MAX_RETRIES,
            retry_middle_attempts: DEFAULT_RETRY_MIDDLE_ATTEMPTS,
            retry_long_wait_minutes: DEFAULT_RETRY_LONG_WAIT_MINUTES,
            max_active_files: 3,
            max_chunks_per_file: 4,
            max_connections_per_host: rd_http::DEFAULT_CONNECTIONS_PER_HOST,
            external_connections_per_file: 0,
            external_parallel_files: 0,
            speed_limit_bytes_per_second: None,
            upload_limit_bytes_per_second: None,
            generate_sha256: true,
            global_proxy_profile_id: None,
            custom_ca_pem: None,
            pause_during_postprocess: true,
            sequential_packages: false,
            replace_slow_connections: true,
            auto_retry_failed: false,
            auto_retry_interval_hours: DEFAULT_AUTO_RETRY_INTERVAL_HOURS,
            auto_retry_max_rounds: DEFAULT_AUTO_RETRY_MAX_ROUNDS,
            disabled_kinds: Vec::new(),
            account_traffic_action: rd_core::AccountTrafficAction::default(),
            account_traffic_overrides: std::collections::BTreeMap::new(),
            multihoster_host_order: std::collections::BTreeMap::new(),
        }
    }
}

impl SchedulerConfig {
    /// Creates local-first defaults for a download directory.
    #[must_use]
    pub fn for_directory(downloads_directory: PathBuf) -> Self {
        Self {
            downloads_directory,
            max_active_files: 3,
            max_chunks_per_file: 4,
            max_connections_per_host: rd_http::DEFAULT_CONNECTIONS_PER_HOST,
            external_parallel_files: 0,
            speed_limit_bytes_per_second: None,
            capacity: rd_files::CapacityService::new(),
            bandwidth: bandwidth::BandwidthService::new(),
            network_defaults: SharedNetworkDefaults::default(),
            postprocess_hold: rd_core::PostprocessHold::new(),
            own_address: None,
            external_url: None,
        }
    }

    /// The service's own listeners, which no plugin request may reach (RA-HOST-01): the API's
    /// address, Click'n'Load's port and, on this machine, the external URL's port.
    #[must_use]
    pub fn own_endpoints(&self) -> rd_plugin_host::OwnEndpoints {
        rd_plugin_host::OwnEndpoints::new(self.own_address)
            .with_external_url(self.external_url.as_ref())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StopReason {
    Paused,
    Cancelled,
    /// Stopped by a policy rather than by a person, with the cause that has to survive the
    /// process so the matching release can find it again.
    Blocked(BlockReason),
}

/// Cloneable queue control surface used by REST handlers.
#[derive(Clone)]
pub struct SchedulerHandle {
    database: Database,
    config: Arc<SchedulerConfig>,
    clients: ClientPool,
    resolvers: rd_plugin_host::ResolverService,
    /// Providers that encrypt on the client: the address and how its bytes become a file
    /// (RD-103-02, ADR 0011). Empty on an install with no such plugin, which is every
    /// download that has ever run here so far.
    transforms: Arc<rd_plugin_host::extension::StreamTransformProviders>,
    captcha: rd_captcha::CaptchaBroker,
    secrets: rd_secrets::SecretStore,
    max_active_files: Arc<AtomicUsize>,
    max_chunks_per_file: Arc<AtomicUsize>,
    external_connections_per_file: Arc<AtomicUsize>,
    external_parallel_files: Arc<AtomicUsize>,
    max_retries: Arc<AtomicU32>,
    retry_middle_attempts: Arc<AtomicU32>,
    retry_long_wait_minutes: Arc<AtomicU32>,
    generate_sha256: Arc<AtomicBool>,
    pause_during_postprocess: Arc<AtomicBool>,
    /// Package by package (RD-1410-01); see `dispatch_order.rs`.
    sequential_packages: Arc<AtomicBool>,
    /// The automatic retry of failed downloads (RD-191-12); see `auto_retry.rs`.
    auto_retry_failed: Arc<AtomicBool>,
    auto_retry_interval_hours: Arc<AtomicU32>,
    auto_retry_max_rounds: Arc<AtomicU32>,
    /// Whether the last pass of the automatic retry found it on; `true` at a start, so the
    /// first pass clears due times a switched-off retry left behind.
    auto_retry_was_enabled: Arc<AtomicBool>,
    /// Transfer kinds the operator switched off. Read on every dispatch so a change takes
    /// effect without a restart.
    disabled_kinds: Arc<Mutex<Vec<rd_core::DownloadKind>>>,
    network_defaults: SharedNetworkDefaults,
    active: Arc<Mutex<ActiveState>>,
    /// Why the network context holds the queue (battery, metered); `None` = running.
    network_hold: Arc<holds::Holds>,
    /// The timed pause of the whole queue (RD-190-20); its record is persisted, this is the copy
    /// the supervise loop checks the end against.
    queue_pause: Arc<Mutex<Option<QueuePause>>>,
    /// The files a reconnect paused and may resume (RD-1630-06); see `reconnect_pauses.rs`.
    reconnect_pauses: Arc<Mutex<std::collections::HashSet<rd_core::DownloadId>>>,
    /// Hosters holding back their free downloads after an IP limit.
    host_blocks: hostblock::HostBlocks,
    /// Accounts whose traffic is used up, and what the setting makes of that (RD-1190-14).
    traffic_holds: account_traffic::TrafficHolds,
    /// Packages whose start snapshot of their account's traffic is logged (RD-1591-05).
    package_traffic: package_traffic::PackageTraffic,
    /// The connections of each hoster account, shared by its files (RD-1690-02).
    account_gates: rd_http::AccountGates,
    /// The link a file waits with for a free connection, for its next attempt (RD-1600-09).
    account_links: account_links::AccountLinks,
    /// Which account a hoster link starts on, the pairs of an account and a hoster held for
    /// now, and the files that wait because every account of their hoster is (RD-1540-01).
    routing: account_route::AccountRouting,
    /// Connections one host may see, and the hosts that proved they ignore ranges.
    host_limits: HostLimits,
    /// A plugin's premium concurrency gate, carrying the limit it is currently sized for so
    /// an upgraded manifest can resize it instead of waiting for a restart.
    provider_slots: Arc<Mutex<HashMap<PluginId, provider::ProviderGate>>>,
    /// One free download per hoster; separate from `provider_slots` so a free download
    /// never consumes a premium account's concurrency (or the other way round).
    free_slots: Arc<Mutex<HashMap<PluginId, Arc<Semaphore>>>>,
    runners: Arc<runner::RunnerRegistry>,
    /// Smoothed transfer rates, sampled by the supervise loop. In memory only.
    rates: Arc<rates::RateSampler>,
    /// How fast each hoster delivers, until the next flush (RD-1750-02).
    hoster_speeds: Arc<hoster_speed::HosterSpeeds>,
    /// What holds the transfers up, and the slow connections replaced (RD-1710-02).
    pace: rd_http::PaceBook,
    /// One package move at a time between the same drives (RD-1640-06). The start carries on
    /// unfinished moves in the background (`recover_storage_work`) while a category change or a
    /// completed file can start one for the same package.
    move_turns: Arc<move_turns::MoveTurns>,
    /// Whose turn it is to put a finished file into a folder (RD-1620-24).
    places: Arc<places::Places>,
    /// The places a fetched file is checked at (RD-1790-02).
    checks: Arc<checks::Checks>,
    /// The folders of unfinished videos that do not answer (RD-1640-06).
    silent_folders: Arc<promised::SilentFolders>,
    /// The mount points package folders were seen on (RD-1630-04).
    drives: Arc<drives::Drives>,
    /// Becomes `true` once the start's background storage work (`recover_storage_work`) has
    /// run, so a caller can tell a move it starts itself from one the start resumed.
    storage_recovered: Arc<tokio::sync::watch::Sender<bool>>,
    /// The free-space probes still running past their deadline (RD-1560-06).
    capacity_probes: Arc<capacity_probe::CapacityProbes>,
    shutdown: CancellationToken,
    /// The queue reads of the dispatch pass and its supervision steps: the tests hold a pass to
    /// one read of the startable rows and a switched-off kind to one more (TR-08, TR-18;
    /// re-audit 1.9.1, RA-TR-07), a pass with every place taken to at most one narrow read and a
    /// supervision step to as many reads with many files as with one (RD-1560-20).
    #[cfg(test)]
    reads: Arc<queue_reads::ReadLog>,
    /// Where a test stops a package move at one file (RD-1620-08).
    #[cfg(test)]
    move_gate: Arc<control::MoveGate>,
}

impl SchedulerHandle {
    /// Default download directory used when no category applies.
    #[must_use]
    pub fn downloads_directory(&self) -> &std::path::Path {
        &self.config.downloads_directory
    }

    /// The retry budget and stages as configured now.
    pub(crate) fn retry_schedule(&self) -> retry::RetrySchedule {
        retry::RetrySchedule {
            max_retries: self.max_retries.load(Ordering::Acquire),
            middle_attempts: self.retry_middle_attempts.load(Ordering::Acquire),
            long_wait_minutes: self.retry_long_wait_minutes.load(Ordering::Acquire),
        }
    }

    pub(crate) fn max_chunks_per_file(&self) -> usize {
        self.max_chunks_per_file.load(Ordering::Acquire)
    }

    /// The shared per-host connection policy, handed to every transfer engine.
    pub(crate) fn host_limits(&self) -> &HostLimits {
        &self.host_limits
    }

    /// How many chunks a file from this host may be split into.
    ///
    /// One, once the host has answered a ranged request with something else: the automatic
    /// retry then asks for the whole file in a single connection, which is what pressing
    /// start again used to do by accident.
    pub(crate) fn chunk_budget(&self, url: &Url) -> usize {
        if self.host_limits.ignores_ranges(url) {
            1
        } else {
            self.max_chunks_per_file()
        }
    }

    pub(crate) fn generate_sha256(&self) -> bool {
        self.generate_sha256.load(Ordering::Acquire)
    }
}
