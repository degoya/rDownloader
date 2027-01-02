//! Dispatch of non-HTTP files (e.g. Usenet) to pluggable runners inside the shared queue.

use std::{
    collections::HashMap,
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use anyhow::{Context, Result};
use async_trait::async_trait;
use rd_core::{DownloadFile, DownloadKind, DownloadPackage, DownloadState, Failure};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::SchedulerHandle;

/// Result of one runner attempt for a single file.
#[derive(Debug)]
pub enum RunOutcome {
    /// File is complete and stored under `final_name` inside the package destination.
    Completed { final_name: String },
    /// Payload is complete at `part_path`, in staging: the queue verifies it, decides the name
    /// by the collision rule and puts it in place, as for an HTTP download (RD-1620-24). Only
    /// from a runner that [`ExternalRunner::leaves_in_staging`].
    Fetched { part_path: std::path::PathBuf },
    /// The attempt is over and the row already says how: a file the collision rule left out,
    /// or one that waits for an answer ([`SchedulerHandle::place_late`]).
    Settled,
    /// Payload is complete but the engine keeps working in the background (a seeding
    /// torrent); the slot is released now and the engine owns the terminal transition.
    Detached { state: DownloadState },
    /// Cancelled or paused through the cancellation token (state is derived from the request).
    Stopped,
    /// Attempt failed; retry policy follows the failure category.
    Failed(Failure),
}

/// The runtime limits one runner attempt has to work within.
///
/// Bundled rather than passed as two more positional arguments: both values describe the
/// same thing — how much of the machine and the line this one attempt may use.
#[derive(Clone)]
pub struct RunLimits {
    /// Connections one file runner may hold (NNTP, …); `0` lifts the cap and leaves the
    /// transport to its own server limits.
    pub max_parallel_requests: usize,
    /// Byte pacing for this transfer's scope; unlimited when no profile applies.
    pub bandwidth: rd_limits::ScopedLimiter,
    /// The address rule the file's own address keeps to, when a stranger's document or page
    /// proposed it (RD-150-03). The queue has already checked the address against it before
    /// the runner starts; a runner that opens its own sockets (FTP, SFTP) holds every
    /// connection to it as well. `None` for an address the person gave.
    pub address_policy: Option<rd_http::AddressPolicy>,
}

/// A transport that executes queued files of one kind (segments, articles, …).
#[async_trait]
pub trait ExternalRunner: Send + Sync {
    fn kind(&self) -> DownloadKind;
    /// Files of this kind allowed to run concurrently.
    fn slot_capacity(&self) -> usize;
    /// Files of this kind allowed to run right now, asked on every dispatch pass.
    ///
    /// `requested_files` is the operator's parallel-file setting, `0` for "let the runner
    /// decide" (RD-130-22). A runner whose right number depends on its own load - Usenet,
    /// which sizes it by the articles its running files still hold - answers here; every
    /// other one keeps its fixed [`Self::slot_capacity`].
    fn dispatch_capacity(&self, _requested_files: usize) -> usize {
        self.slot_capacity()
    }
    /// Whether running files of this kind occupy one of the `max_active_files` slots.
    /// Open-ended jobs (live recordings) return `false` so they never starve the queue;
    /// their concurrency stays bounded by [`Self::slot_capacity`].
    fn counts_against_global_limit(&self) -> bool {
        true
    }
    /// Whether all running files of this kind together occupy a single `max_active_files`
    /// slot, because they are one transfer: files that share one connection pool (Usenet)
    /// add work to it, not connections (RD-130-22). Their number stays bounded by
    /// [`Self::dispatch_capacity`].
    fn shares_one_global_slot(&self) -> bool {
        false
    }
    /// What this runner can do with data that is already on disk (RD-150-02).
    ///
    /// No default on purpose: a runner added later has to say whether it resumes, rechecks
    /// and adopts, rather than inheriting an answer that is true of somebody else.
    fn reuse(&self) -> rd_core::ReuseCapability;
    /// Whether the runner fetches into the staging file and hands it over with
    /// [`RunOutcome::Fetched`], under the name its row had at the start (FTP, SFTP, object
    /// storage). The queue then applies the collision rule before the first byte, too.
    fn leaves_in_staging(&self) -> bool {
        false
    }
    /// How the multi-source transfer fetches a mirror of this transport (RD-150-03): FTP and
    /// SFTP answer with a source that opens a connection at a chunk's offset. `None` for a
    /// transport whose files cannot be read from an offset on demand.
    fn range_source(&self) -> Option<Arc<dyn rd_http::RangeSource>> {
        None
    }
    /// What this transport's connections are doing right now (RD-1270-21): Usenet answers
    /// per running file and per server. `None` for a transport without a pool of its own.
    fn live_connections(&self) -> Option<crate::LiveConnections> {
        None
    }
    /// Called once at the start, before the first dispatch, with the queue the runner works
    /// for. A runner that fetches over HTTP itself keeps it, to go out on each file's
    /// [`SchedulerHandle::transfer_network`] (RD-1320-05). Nothing by default.
    fn attach(&self, _scheduler: &SchedulerHandle) {}
    async fn run(
        &self,
        file: &DownloadFile,
        package: &DownloadPackage,
        cancellation: CancellationToken,
        limits: RunLimits,
    ) -> Result<RunOutcome>;
}

/// What the built-in HTTP transfer does with data on disk: chunks resume from their recorded
/// checkpoints and are guarded by the validators rather than re-hashed, a finished file already
/// in place is adopted after a restart, the payload is verified when a digest is configured,
/// and a taken name follows the collision policy.
pub const HTTP_REUSE: rd_core::ReuseCapability = rd_core::ReuseCapability {
    resume_partial: true,
    recheck_partial: false,
    adopt_completed: true,
    verify_completed: true,
    applies_collision_policy: true,
};

/// Runner registry with a per-kind count of running files.
#[derive(Default)]
pub(crate) struct RunnerRegistry {
    runners: HashMap<DownloadKind, Arc<dyn ExternalRunner>>,
    /// Files of each kind running right now. A count rather than a semaphore sized once,
    /// because a runner's capacity may change between two passes (RD-130-22).
    running: Mutex<HashMap<DownloadKind, Arc<AtomicUsize>>>,
}

/// One running file's place in its kind's count; given back when it is dropped.
pub(crate) struct KindSlot(Arc<AtomicUsize>);

impl Drop for KindSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl RunnerRegistry {
    pub(crate) fn new(runners: Vec<Arc<dyn ExternalRunner>>) -> Self {
        Self {
            runners: runners
                .into_iter()
                .map(|runner| (runner.kind(), runner))
                .collect(),
            running: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn get(&self, kind: DownloadKind) -> Option<Arc<dyn ExternalRunner>> {
        self.runners.get(&kind).cloned()
    }

    /// Every registered runner.
    pub(crate) fn all(&self) -> impl Iterator<Item = &Arc<dyn ExternalRunner>> {
        self.runners.values()
    }

    /// Every registered runner's declaration.
    pub(crate) fn reuse(&self) -> Vec<(DownloadKind, rd_core::ReuseCapability)> {
        self.runners
            .iter()
            .map(|(kind, runner)| (*kind, runner.reuse()))
            .collect()
    }

    /// Non-blocking slot acquisition; `None` when the kind is saturated.
    ///
    /// `requested_files` is handed to [`ExternalRunner::dispatch_capacity`]. The count is
    /// compared and raised under the registry's lock, so two passes cannot both take the
    /// last place; it only ever falls outside the lock, which errs on the safe side.
    pub(crate) async fn try_slot(
        &self,
        kind: DownloadKind,
        requested_files: usize,
    ) -> Option<KindSlot> {
        let runner = self.runners.get(&kind)?;
        let mut running = self.running.lock().await;
        let count = Arc::clone(running.entry(kind).or_default());
        if count.load(Ordering::Acquire) >= runner.dispatch_capacity(requested_files).max(1) {
            return None;
        }
        count.fetch_add(1, Ordering::AcqRel);
        Some(KindSlot(count))
    }
}

impl SchedulerHandle {
    /// What each transfer kind this service runs can reuse, the built-in HTTP transfer first
    /// and the registered runners after it in a stable order.
    #[must_use]
    pub fn reuse_capabilities(&self) -> Vec<(DownloadKind, rd_core::ReuseCapability)> {
        let mut runners = self.runners.reuse();
        runners.sort_by_key(|(kind, _)| format!("{kind:?}"));
        std::iter::once((DownloadKind::Http, HTTP_REUSE))
            .chain(runners)
            .collect()
    }

    /// Verifies a package destination has room for `remaining` bytes; `None` means no
    /// runner could state a size and the headroom policy applies.
    ///
    /// Returns `false` when the target was blocked instead. The caller marks the file
    /// `Blocked` with the reason `capacity`, and releasing the root requeues it — no retry is
    /// burned.
    pub(crate) async fn ensure_capacity(
        &self,
        destination: &str,
        remaining: Option<u64>,
    ) -> Result<bool> {
        if destination.is_empty() {
            return Ok(true);
        }
        let destination = std::path::Path::new(destination);
        let verdict = match self.capacity().check(destination, remaining).await {
            Ok(verdict) => verdict,
            // A destination that cannot be probed (a network share down, no part of it
            // existing) is left to the runner's own error handling rather than blocking the
            // whole root. One not created yet is probed on its nearest existing ancestor.
            Err(error) => {
                tracing::debug!(%error, "capacity check skipped for an unprobeable destination");
                return Ok(true);
            }
        };
        let Some(shortfall) = verdict.shortfall() else {
            return Ok(true);
        };
        let target = self.capacity().target_for(destination).await;
        // Through the shared helper, not `set_blocked` alone: a block that is only in memory
        // is invisible to the interface until the next supervision tick and does not survive a
        // restart, so `storage_auto_resume = false` did not actually hold the root.
        self.record_storage_block(target, destination, shortfall)
            .await?;
        Ok(false)
    }

    /// Adds a single-file payload an external runner finished to the content index, hashed here
    /// because the runner states no digest. Only while SHA-256 generation is on — the same
    /// switch that decides whether HTTP payloads are hashed — and only for a regular file: a
    /// torrent's or a gallery's tree is not one file with one digest.
    async fn index_external_payload(
        &self,
        id: rd_core::DownloadId,
        destination: &Path,
        name: &str,
    ) {
        if !self.generate_sha256() || destination.as_os_str().is_empty() {
            return;
        }
        let path = destination.join(name);
        if !tokio::fs::metadata(&path)
            .await
            .is_ok_and(|metadata| metadata.is_file())
        {
            return;
        }
        match rd_files::compute_checksum(&path, rd_core::ChecksumAlgorithm::Sha256).await {
            Ok(computed) => {
                let digest = rd_core::ExpectedChecksum {
                    algorithm: computed.algorithm,
                    value: computed.value,
                };
                crate::collision::index_finished(self, id, &path, Some(&digest)).await;
            }
            Err(error) => {
                tracing::warn!(download_id = %id, %error, "the finished file was not hashed for the index");
            }
        }
    }

    /// Runs one file through its external runner and maps the outcome to queue states.
    pub(crate) async fn run_external(
        &self,
        runner: Arc<dyn ExternalRunner>,
        file: &DownloadFile,
        cancellation: CancellationToken,
    ) -> Result<()> {
        if let Some(failure) = self.waits_for_drive(file).await? {
            return crate::failures::record_error(self, file, failure).await;
        }
        let package = self
            .database
            .get_package(file.package_id)
            .await?
            .context("download package not found")?;
        if file.state == DownloadState::RetryWait {
            self.database
                .transition_download(file.id, DownloadState::Queued)
                .await?;
        }
        self.database
            .transition_download(file.id, DownloadState::Resolving)
            .await?;
        // A link a document or a page proposed is judged before its runner is handed it
        // (RD-150-03): an address that points at this machine — or, unless the person handed
        // the document over, into their network — never reaches it. The runner also holds every
        // connection of the run to the rule (`RunLimits::address_policy`): FTP and SFTP their
        // own, yt-dlp, gallery-dl and streamlink through a gateway (RD-1670-01).
        let address_policy = self.address_policy_for(file.id).await?;
        if let Some(policy) = &address_policy
            && let Err(rd_http::TargetRefusal::Refused(refused)) =
                rd_http::check_target(policy, &rd_http::SystemLookup, &file.source).await
        {
            tracing::warn!(
                download_id = %file.id,
                address = ?refused.address,
                "a proposed link points at an address it may not reach; it is not handed over"
            );
            return crate::failures::record_error(self, file, crate::worker::internal_address())
                .await;
        }
        // Before a byte is fetched, as for HTTP: a file that is there already, a name that is
        // taken (RD-1620-24).
        let place = if runner.leaves_in_staging() {
            match self.choose_place(file, &package.destination).await? {
                ControlFlow::Continue(place) => Some(place),
                ControlFlow::Break(()) => return Ok(()),
            }
        } else {
            None
        };
        let file = place.as_ref().map_or(file, |place| &place.file);
        // Every non-HTTP transport passes through here, so one check covers Usenet,
        // torrent, media, gallery and stream instead of five separate ones.
        let remaining = crate::capacity::remaining_bytes(file);
        if !self
            .ensure_capacity(&package.destination, remaining)
            .await?
        {
            // With the cause the HTTP path records (RD-1270-08): releasing the root requeues
            // only downloads blocked for `capacity`, so a bare `Blocked` stayed there for good.
            self.database
                .block_download(file.id, crate::BlockReason::Capacity.as_str())
                .await?;
            return Ok(());
        }
        self.database
            .transition_download(file.id, DownloadState::Downloading)
            .await?;
        let limits = RunLimits {
            max_parallel_requests: self
                .external_connections_per_file
                .load(std::sync::atomic::Ordering::Acquire),
            bandwidth: self.scoped_limiter(file).await,
            address_policy,
        };
        match runner.run(file, &package, cancellation, limits).await? {
            RunOutcome::Completed { final_name } => {
                // One plain name below the package folder, whatever the runner reported: a
                // torrent's name is the metadata's, unchecked (RD-1540-05).
                let final_name = crate::control::stored_name(&final_name);
                self.database
                    .transition_download(file.id, DownloadState::Verifying)
                    .await?;
                self.database
                    .complete_download(file.id, final_name.clone(), None)
                    .await?;
                let folder = if file.kind == DownloadKind::Usenet {
                    self.set_folder(file.package_id, Path::new(&package.destination))
                        .await?
                } else {
                    PathBuf::from(&package.destination)
                };
                // Hashing the finished payload for the content index is verification work:
                // release the download place first, as `finish_download` does.
                self.release_download_slot(file.id).await;
                self.index_external_payload(file.id, &folder, &final_name)
                    .await;
                Ok(())
            }
            RunOutcome::Fetched { part_path } => {
                let place = place
                    .as_ref()
                    .context("a runner left a file in staging without announcing it")?;
                crate::worker::finish_download(
                    self,
                    &place.file,
                    &place.root,
                    &place.staging,
                    &part_path,
                    place.final_path.clone(),
                )
                .await
            }
            RunOutcome::Settled => Ok(()),
            RunOutcome::Detached { state } => {
                self.database.transition_download(file.id, state).await?;
                Ok(())
            }
            RunOutcome::Stopped => crate::worker::transition_stopped(self, file).await,
            // The same way as an HTTP failure, so a mirror group hands its turn on and an IP
            // limit holds the hoster back for an FTP, SFTP, bucket or plugin member as well
            // (audit 1.9.1, TR-03).
            RunOutcome::Failed(failure) => crate::failures::record_error(self, file, failure).await,
        }
    }
}

#[cfg(test)]
mod registry_tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use rd_core::{DownloadFile, DownloadKind, DownloadPackage};
    use tokio_util::sync::CancellationToken;

    use super::{ExternalRunner, RunLimits, RunOutcome, RunnerRegistry};

    /// A runner whose capacity is whatever the test says it is at the moment.
    struct Elastic(Arc<AtomicUsize>);

    #[async_trait::async_trait]
    impl ExternalRunner for Elastic {
        fn kind(&self) -> DownloadKind {
            DownloadKind::Usenet
        }

        fn slot_capacity(&self) -> usize {
            8
        }

        fn reuse(&self) -> rd_core::ReuseCapability {
            rd_core::ReuseCapability::default()
        }

        fn dispatch_capacity(&self, requested_files: usize) -> usize {
            if requested_files > 0 {
                requested_files
            } else {
                self.0.load(Ordering::Acquire)
            }
        }

        async fn run(
            &self,
            _file: &DownloadFile,
            _package: &DownloadPackage,
            _cancellation: CancellationToken,
            _limits: RunLimits,
        ) -> anyhow::Result<RunOutcome> {
            Ok(RunOutcome::Stopped)
        }
    }

    #[tokio::test]
    async fn the_capacity_is_asked_on_every_pass_and_places_come_back() {
        let capacity = Arc::new(AtomicUsize::new(2));
        let registry = RunnerRegistry::new(vec![Arc::new(Elastic(Arc::clone(&capacity)))]);
        let first = registry.try_slot(DownloadKind::Usenet, 0).await;
        let second = registry.try_slot(DownloadKind::Usenet, 0).await;
        assert!(first.is_some() && second.is_some());
        assert!(registry.try_slot(DownloadKind::Usenet, 0).await.is_none());

        // The runner decides it can take a third: the next pass gives it one.
        capacity.store(3, Ordering::Release);
        let third = registry.try_slot(DownloadKind::Usenet, 0).await;
        assert!(third.is_some());
        assert!(registry.try_slot(DownloadKind::Usenet, 0).await.is_none());

        // Down to one: nothing new starts until the running files are below it.
        capacity.store(1, Ordering::Release);
        drop(first);
        assert!(registry.try_slot(DownloadKind::Usenet, 0).await.is_none());
        drop(second);
        drop(third);
        assert!(registry.try_slot(DownloadKind::Usenet, 0).await.is_some());
    }

    #[tokio::test]
    async fn the_operators_number_reaches_the_runner() {
        let registry = RunnerRegistry::new(vec![Arc::new(Elastic(Arc::new(AtomicUsize::new(8))))]);
        let only = registry.try_slot(DownloadKind::Usenet, 1).await;
        assert!(only.is_some());
        assert!(registry.try_slot(DownloadKind::Usenet, 1).await.is_none());
    }

    #[tokio::test]
    async fn a_kind_without_a_runner_gets_no_slot() {
        let registry = RunnerRegistry::new(Vec::new());
        assert!(registry.try_slot(DownloadKind::Torrent, 0).await.is_none());
    }
}
