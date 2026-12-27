//! BitTorrent engine embedded via librqbit: one shared session (DHT, trackers, PEX,
//! seeding), an [`ExternalRunner`] driving one queue row per torrent, the seeding
//! service that completes rows once the ratio or time limit is reached, and the two manual
//! actions on a torrent's data: a recheck and a move to another folder (RD-1100-10).
//!
//! Known gap: librqbit has no web-seed (BEP 19) support.

#![warn(unreachable_pub)]

mod adding;
mod announce_guard;
mod announce_list;
mod bencode;
mod builder;
mod dropped_seeds;
mod error;
mod fetch;
mod forget;
mod ip_family;
mod kill_switch;
mod limits;
mod metadata;
mod network;
mod plan;
mod port_probe;
mod port_test;
mod prefetch;
mod priority;
mod proxy;
mod recheck;
mod registry;
mod relocate;
mod resume;
mod runner;
mod scrape_run;
mod seeding;
mod session;
mod stats;
#[cfg(test)]
mod test_swarm;
mod tracker_change;
mod tracker_reach;
mod tracker_rows;
mod trackers;
mod upnp;

use std::{path::PathBuf, sync::Arc};

use anyhow::{Context, Result};
use rd_core::TorrentSettings;
use rd_db::Database;
use rd_scheduler::ExternalRunner;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

pub use builder::TorrentServiceBuilder;
pub use error::{TorrentError, TorrentErrorKind, port_in_use, retry_after_seconds, torrent_kind};
pub use forget::TorrentLocation;
pub use metadata::{ParsedTorrent, parse_torrent};
pub use network::{INTERFACE_CHECK_INTERVAL, NetworkInterface, TorrentNetworkStatus, interfaces};
pub use port_test::{TorrentPortTest, TorrentPortVerdict};
pub use prefetch::PREFETCH_TTL;
pub use runner::TorrentRunner;
pub use session::CAPABILITIES;
pub use stats::{STATS_INTERVAL, peer_page_size};
pub use trackers::{REANNOUNCE_INTERVAL, SCRAPE_FRESHNESS, is_stale};
pub use upnp::{TorrentUpnpSkipped, UPNP_SKIPPED_NO_CA_STORE};

/// Maximum accepted size of one uploaded `.torrent` metadata file.
pub const MAX_TORRENT_BYTES: usize = 16 * 1024 * 1024;

/// Settings shared between the engine and the settings endpoint. Port and rate limits
/// apply when the session is (re)created on the next start.
pub type SharedTorrentSettings = Arc<RwLock<TorrentSettings>>;

/// Reads the torrent settings from the `service.settings` blob.
///
/// Read once at start-up, field by field (owner, 2026-10-04, RA-DB-02): a value that does not
/// parse reads as its default with a warning naming it, instead of refusing the start; only
/// the scheduler's runtime values refuse one.
pub(crate) async fn load_torrent_settings(database: &Database) -> Result<TorrentSettings> {
    database.service_settings_per_field().await
}

/// Creates the shared settings handle from the database.
pub async fn shared_settings(database: &Database) -> Result<SharedTorrentSettings> {
    Ok(Arc::new(RwLock::new(
        load_torrent_settings(database).await?,
    )))
}

/// Where uploaded and fetched `.torrent` files are kept below the service data directory.
pub(crate) fn torrent_folder(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("torrents")
}

pub(crate) struct ServiceInner {
    pub database: Database,
    pub settings: SharedTorrentSettings,
    /// Session persistence and stored `.torrent` files live below this directory.
    pub data_dir: PathBuf,
    /// Session default; every torrent overrides it with its package folder.
    pub default_output: PathBuf,
    /// The live session, rebuildable when a construction-time setting changes.
    session: RwLock<Option<session::SessionSlot>>,
    /// Incarnation counter handed to every session build.
    generation: std::sync::atomic::AtomicU64,
    /// The lowest torrent id not handed out yet (`adding`).
    next_torrent_id: std::sync::Mutex<usize>,
    /// Which queue row maps to which torrent, for downloading and seeding rows alike.
    pub registry: RwLock<registry::Registry>,
    /// Wakes the seeding supervisor when a policy changes, so a lowered limit takes effect
    /// immediately instead of at the next tick.
    pub seeding_nudge: tokio::sync::Notify,
    /// Whether the kill switch currently holds torrent traffic.
    pub kill_switch_engaged: std::sync::atomic::AtomicBool,
    /// The rows whose torrents the kill switch paused, so its release resumes exactly those and
    /// a resume that failed is tried again at the next check (RD-1120-04).
    pub kill_switch_held: tokio::sync::Mutex<std::collections::HashSet<rd_core::DownloadId>>,
    /// Why the last session rebuild failed; the previous session keeps running.
    pub rebuild_error: RwLock<Option<String>>,
    /// Rows whose files a move is carrying to another folder right now (RD-1100-10). Kept here
    /// rather than read from the journal: the journal is for the next start, and a torrent state
    /// written over it by another control must not decide whether a move runs.
    ///
    /// The same map holds the rows that are being added to the session right now, by a run, a
    /// recheck or a seed taken up, so that a move and an add of one torrent exclude each other.
    pub(crate) gates: relocate::Gates,
    /// The chosen tracker lists the engine's torrents were added with (RD-1630-06).
    pub(crate) applied_trackers: std::sync::Mutex<tracker_change::AppliedTrackers>,
    /// Seeds that are out of the engine and wait to be taken up again (RD-1630-06).
    pub(crate) dropped_seeds: dropped_seeds::DroppedSeeds,
    /// Rows whose trackers are being scraped right now; one scrape per torrent at a time.
    pub(crate) scraping: std::sync::Mutex<std::collections::HashSet<rd_core::DownloadId>>,
    /// Vault handle used to resolve the proxy password; absent in tests. Set only by the
    /// builder, before any task holds the service (RD-1500-04).
    pub secrets: Option<rd_secrets::SecretStore>,
    /// Active bandwidth profile, so a scheduled limit reaches the engine too; absent in
    /// tests and when no profile is configured.
    pub bandwidth: Option<rd_scheduler::BandwidthService>,
    /// Asks whether the platform trust store works, which decides whether a session may ask
    /// the router for a UPnP mapping (RD-1500-01); a fixed answer in tests.
    pub(crate) trust_probe: upnp::TrustProbe,
    /// Whether the skipped UPnP request has been named in the log already.
    pub(crate) upnp_skip_logged: std::sync::atomic::AtomicBool,
    /// Asks whether the system has IPv6 at all (RD-1700-01); a fixed answer in tests.
    pub(crate) ipv6_probe: ip_family::Ipv6Probe,
    /// Whether its absence has been named in the log already.
    pub(crate) ipv6_missing_logged: std::sync::atomic::AtomicBool,
    /// Keeps every session on loopback, without DHT and local discovery; only a test sets it.
    pub(crate) loopback_only: bool,
    pub shutdown: CancellationToken,
}

/// Cloneable engine handle shared by the runner, the API and the seeding loop.
#[derive(Clone)]
pub struct TorrentService {
    pub(crate) inner: Arc<ServiceInner>,
}

impl TorrentService {
    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
    }

    /// Directory where uploaded `.torrent` files are stored.
    #[must_use]
    pub fn torrent_file_directory(&self) -> PathBuf {
        torrent_folder(&self.inner.data_dir)
    }

    /// Directory librqbit persists its session in; a full backup copies it (RD-160-01).
    #[must_use]
    pub fn session_directory(&self) -> PathBuf {
        forget::session_folder(&self.inner.data_dir)
    }

    /// Parses and stores an uploaded `.torrent` below the service data directory.
    ///
    /// The directory is canonicalized before the final path is built. This is important when
    /// the service was started with its default relative `data/` path: queue sources use
    /// `file://` URLs, which can only be constructed from absolute paths.
    pub async fn store_torrent_file(&self, bytes: &[u8]) -> Result<(ParsedTorrent, PathBuf)> {
        anyhow::ensure!(
            bytes.len() <= MAX_TORRENT_BYTES,
            "torrent file exceeds the 16 MiB limit"
        );
        let parsed = parse_torrent(bytes)?;
        let directory = self.torrent_file_directory();
        tokio::fs::create_dir_all(&directory)
            .await
            .with_context(|| format!("create torrent directory {}", directory.display()))?;
        let directory = dunce::canonicalize(&directory)
            .with_context(|| format!("resolve torrent directory {}", directory.display()))?;
        let stored = directory.join(format!("{}.torrent", parsed.info_hash));
        tokio::fs::write(&stored, bytes)
            .await
            .with_context(|| format!("store torrent file {}", stored.display()))?;
        Ok((parsed, stored))
    }

    /// Deletes the stored `.torrent` file behind a finished download when the user opted
    /// out of keeping import history. Only touches a `file://` source, or the copy fetched
    /// for an http(s) one (RD-1320-05), inside the service's torrent directory; magnets and
    /// external paths are left alone.
    pub(crate) async fn discard_stored_torrent_file(&self, file: &rd_core::DownloadFile) {
        if self.inner.settings.read().await.keep_import_history {
            return;
        }
        let Some(path) = self.stored_copy_path(file).await else {
            return;
        };
        let Ok(directory) = dunce::canonicalize(self.torrent_file_directory()) else {
            return;
        };
        if !path.starts_with(&directory) {
            return;
        }
        if let Err(error) = tokio::fs::remove_file(&path).await
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(path = %path.display(), %error, "removing stored torrent file failed");
        }
    }

    /// The persisted torrent state of one queue row, or the defaults when it has none.
    pub(crate) async fn job_state(&self, id: rd_core::DownloadId) -> rd_core::TorrentJobState {
        match self.inner.database.download_torrent_state(id).await {
            Ok(Some(state)) => state,
            Ok(None) => rd_core::TorrentJobState::default(),
            Err(error) => {
                tracing::warn!(download_id = %id, %error, "reading torrent state failed");
                rd_core::TorrentJobState::default()
            }
        }
    }

    /// Edits the persisted torrent state of one queue row in place and returns it as stored.
    ///
    /// The state is one blob several controls write; the edit runs inside the database writer
    /// between its read and its write, so a field another control changed meanwhile is kept
    /// rather than overwritten with an older copy.
    pub(crate) async fn update_job_state(
        &self,
        id: rd_core::DownloadId,
        edit: impl FnOnce(&mut rd_core::TorrentJobState) + Send + 'static,
    ) -> Result<rd_core::TorrentJobState> {
        let edited = self
            .inner
            .database
            .update_download_torrent_state(id, move |state| {
                edit(state);
                Ok::<_, std::convert::Infallible>(())
            })
            .await?;
        match edited {
            Ok((state, ())) => Ok(state),
            Err(never) => match never {},
        }
    }

    /// [`Self::update_job_state`] for an edit that may decline: `None` from `edit` leaves the
    /// state untouched and answers `Ok(None)`.
    pub(crate) async fn edit_job_state<T: Send + 'static>(
        &self,
        id: rd_core::DownloadId,
        edit: impl FnOnce(&mut rd_core::TorrentJobState) -> Option<T> + Send + 'static,
    ) -> Result<Option<(rd_core::TorrentJobState, T)>> {
        let edited = self
            .inner
            .database
            .update_download_torrent_state(id, move |state| edit(state).ok_or(()))
            .await?;
        Ok(edited.ok())
    }

    /// Replaces the whole torrent state of one queue row, for the tests' fixtures.
    #[cfg(test)]
    pub(crate) async fn store_job_state(
        &self,
        id: rd_core::DownloadId,
        state: rd_core::TorrentJobState,
    ) {
        self.update_job_state(id, move |stored| *stored = state)
            .await
            .expect("store the torrent state");
    }

    /// [`Self::update_job_state`] for the bookkeeping writes whose failure is only logged.
    pub(crate) async fn record_job_state(
        &self,
        id: rd_core::DownloadId,
        edit: impl FnOnce(&mut rd_core::TorrentJobState) + Send + 'static,
    ) {
        if let Err(error) = self.update_job_state(id, edit).await {
            tracing::warn!(download_id = %id, %error, "writing torrent state failed");
        }
    }

    /// The add options for one queue row: the package folder plus everything the persisted
    /// plan and tracker list contribute.
    pub(crate) async fn add_options(
        &self,
        id: rd_core::DownloadId,
        destination: &str,
    ) -> librqbit::AddTorrentOptions {
        librqbit::AddTorrentOptions {
            // Retries and restarts resume on top of the already-written payload.
            overwrite: true,
            output_folder: Some(destination.to_owned()),
            // Deselected files are never requested and never preallocated.
            only_files: self.only_files(id).await,
            // The engine has no runtime tracker API, so the persisted list is applied on
            // every add and re-add, without what the settings leave out.
            trackers: self.tracker_urls(id).await,
            ..Default::default()
        }
    }

    /// Re-adds seeding torrents after a restart so they keep uploading.
    ///
    /// A move a stop interrupted is settled first, so every seed below is added from the folder
    /// its package names (RD-1100-10).
    pub async fn recover(&self) -> Result<()> {
        if let Err(error) = self.resolve_relocations().await {
            tracing::warn!(%error, "interrupted torrent moves could not be settled");
        }
        let downloads = self.inner.database.list_downloads().await?;
        for file in downloads.into_iter().filter(|file| {
            file.kind == rd_core::DownloadKind::Torrent
                && file.state == rd_core::DownloadState::Seeding
        }) {
            if let Err(error) = self.take_up_seed(file.id).await {
                tracing::warn!(file = %file.file_name, %error, "seeding torrent could not be resumed");
                self.inner.dropped_seeds.wait(file.id);
            }
        }
        Ok(())
    }

    /// Stops seeding one row and completes it; `Ok(false)` when it was not seeding.
    pub async fn stop_seeding(&self, id: rd_core::DownloadId) -> Result<bool> {
        seeding::stop(self, id, "manual stop").await
    }
}

/// Builds the runner registered with the scheduler.
#[must_use]
pub fn build(service: TorrentService) -> Arc<dyn ExternalRunner> {
    Arc::new(TorrentRunner::new(service))
}
