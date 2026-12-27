//! Building the torrent service: everything its background tasks read is set before the first
//! of them starts (RD-1500-04).
//!
//! The vault and the bandwidth service used to be attached to a running service through
//! `Arc::get_mut`, which found the four task copies of the handle and did nothing: a SOCKS5
//! peer proxy could not be resolved and no bandwidth profile reached the engine. The builder
//! holds them until [`TorrentServiceBuilder::start`], and a started [`TorrentService`] has no
//! way left to take them.

use std::{path::PathBuf, sync::Arc, time::Duration};

use rd_db::Database;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use crate::{
    ServiceInner, SharedTorrentSettings, TorrentService, ip_family::Ipv6Probe, upnp::TrustProbe,
};

/// How often the bandwidth watcher compares the active profile's rates with the session's.
const BANDWIDTH_CHECK_INTERVAL: Duration = Duration::from_secs(15);

/// What a [`TorrentService`] is made of; [`Self::start`] turns it into the running service.
#[must_use = "the torrent service runs only once `start` is called"]
pub struct TorrentServiceBuilder {
    database: Database,
    settings: SharedTorrentSettings,
    data_dir: PathBuf,
    default_output: PathBuf,
    secrets: Option<rd_secrets::SecretStore>,
    bandwidth: Option<rd_scheduler::BandwidthService>,
    trust_probe: TrustProbe,
    ipv6_probe: Ipv6Probe,
    bandwidth_interval: Duration,
    loopback_only: bool,
}

impl TorrentService {
    /// A builder for the service, for a caller that attaches the vault or the bandwidth
    /// service; [`Self::start`] is the short way without either.
    pub fn builder(
        database: Database,
        settings: SharedTorrentSettings,
        data_dir: PathBuf,
        default_output: PathBuf,
    ) -> TorrentServiceBuilder {
        TorrentServiceBuilder {
            database,
            settings,
            data_dir,
            default_output,
            secrets: None,
            bandwidth: None,
            trust_probe: rd_http::platform_trust_problem,
            ipv6_probe: crate::ip_family::ipv6_available,
            bandwidth_interval: BANDWIDTH_CHECK_INTERVAL,
            loopback_only: false,
        }
    }

    /// Creates the service without vault and bandwidth service and starts its background
    /// tasks. The librqbit session itself is created lazily on first use.
    #[must_use]
    pub fn start(
        database: Database,
        settings: SharedTorrentSettings,
        data_dir: PathBuf,
        default_output: PathBuf,
    ) -> Self {
        Self::builder(database, settings, data_dir, default_output).start()
    }
}

impl TorrentServiceBuilder {
    /// The secret store, so a configured SOCKS5 peer proxy can be resolved.
    ///
    /// Optional because the vault is not needed to run torrents, and the integration tests
    /// construct the service without one; a configured proxy then refuses the session rather
    /// than connecting directly.
    pub fn with_secrets(mut self, secrets: rd_secrets::SecretStore) -> Self {
        self.secrets = Some(secrets);
        self
    }

    /// The bandwidth service, so the active profile's rates reach the engine.
    ///
    /// librqbit takes one session-wide rate, so a per-host or per-category torrent limit
    /// cannot be expressed; the bandwidth capability matrix says so rather than accepting
    /// such a limit and ignoring it.
    pub fn with_bandwidth(mut self, bandwidth: rd_scheduler::BandwidthService) -> Self {
        self.bandwidth = Some(bandwidth);
        self
    }

    /// Fixes the trust store's answer, so a test can play a machine without CA certificates
    /// and one with them (RD-1500-01).
    #[cfg(test)]
    pub(crate) fn with_trust_probe(mut self, trust_probe: TrustProbe) -> Self {
        self.trust_probe = trust_probe;
        self
    }

    /// Fixes the answer to whether the system has IPv6 (RD-1700-01).
    #[cfg(test)]
    pub(crate) fn with_ipv6_probe(mut self, ipv6_probe: Ipv6Probe) -> Self {
        self.ipv6_probe = ipv6_probe;
        self
    }

    /// Shortens the bandwidth watcher's interval, so a test sees a profile change applied.
    #[cfg(test)]
    pub(crate) fn with_bandwidth_interval(mut self, interval: Duration) -> Self {
        self.bandwidth_interval = interval;
        self
    }

    /// Keeps every session the service builds on loopback: no DHT, no local discovery, and a
    /// listener on `127.0.0.1`, so a test can transfer without reaching the network.
    #[cfg(test)]
    pub(crate) fn with_loopback_only(mut self) -> Self {
        self.loopback_only = true;
        self
    }

    /// Creates the service and starts the seeding supervision, the statistics broadcast, the
    /// network watch and the bandwidth watcher.
    #[must_use]
    pub fn start(self) -> TorrentService {
        let service = TorrentService {
            inner: Arc::new(ServiceInner {
                database: self.database,
                settings: self.settings,
                data_dir: self.data_dir,
                default_output: self.default_output,
                session: RwLock::new(None),
                generation: std::sync::atomic::AtomicU64::new(0),
                next_torrent_id: std::sync::Mutex::new(0),
                registry: RwLock::new(crate::registry::Registry::default()),
                seeding_nudge: tokio::sync::Notify::new(),
                kill_switch_engaged: std::sync::atomic::AtomicBool::new(false),
                kill_switch_held: tokio::sync::Mutex::new(std::collections::HashSet::new()),
                rebuild_error: RwLock::new(None),
                gates: crate::relocate::Gates::default(),
                applied_trackers: std::sync::Mutex::default(),
                dropped_seeds: crate::dropped_seeds::DroppedSeeds::default(),
                scraping: std::sync::Mutex::new(std::collections::HashSet::new()),
                secrets: self.secrets,
                bandwidth: self.bandwidth,
                trust_probe: self.trust_probe,
                upnp_skip_logged: std::sync::atomic::AtomicBool::new(false),
                ipv6_probe: self.ipv6_probe,
                ipv6_missing_logged: std::sync::atomic::AtomicBool::new(false),
                loopback_only: self.loopback_only,
                shutdown: CancellationToken::new(),
            }),
        };
        tokio::spawn(crate::seeding::supervise(service.clone()));
        tokio::spawn(crate::stats::broadcast_loop(service.clone()));
        tokio::spawn(crate::network::watch(service.clone()));
        tokio::spawn(crate::session::watch_bandwidth(
            service.clone(),
            self.bandwidth_interval,
        ));
        service
    }
}

#[cfg(test)]
#[path = "builder_tests.rs"]
mod tests;
