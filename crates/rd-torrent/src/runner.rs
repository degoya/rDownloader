//! Queue runner: one row drives one torrent — add to the session, download into the
//! package folder, then either hand over to seeding or complete immediately.

use std::{ops::ControlFlow, sync::Arc, time::Duration};

use anyhow::Result;
use async_trait::async_trait;
use librqbit::AddTorrentResponse;
use rd_core::{DownloadFile, DownloadKind, DownloadPackage, DownloadState, Failure, FailureKind};
use rd_scheduler::{ExternalRunner, RunOutcome};
use tokio_util::sync::CancellationToken;

use crate::TorrentService;

const PROGRESS_INTERVAL: Duration = Duration::from_millis(750);

/// Downloads `DownloadKind::Torrent` files.
pub struct TorrentRunner {
    service: TorrentService,
    /// Read on every dispatch pass, so a changed limit needs no restart (RD-1240-16).
    slots: crate::limits::ActiveDownloads,
    /// The queue this runner works for, handed over at its start: a `.torrent` address is
    /// fetched on the row's own network (RD-1320-05).
    scheduler: std::sync::OnceLock<rd_scheduler::SchedulerHandle>,
}

impl TorrentRunner {
    #[must_use]
    pub fn new(service: TorrentService) -> Self {
        let slots =
            crate::limits::ActiveDownloads::new(std::sync::Arc::clone(&service.inner.settings));
        Self {
            service,
            slots,
            scheduler: std::sync::OnceLock::new(),
        }
    }
}

#[async_trait]
impl ExternalRunner for TorrentRunner {
    fn kind(&self) -> DownloadKind {
        DownloadKind::Torrent
    }

    /// Pieces are hash-checked before they count, so a stopped torrent resumes from what
    /// verifies and a finished one found on disk is adopted by that same check; the torrent's
    /// own file tree is kept, so the collision policy does not rename inside it.
    fn reuse(&self) -> rd_core::ReuseCapability {
        rd_core::ReuseCapability {
            resume_partial: true,
            recheck_partial: true,
            adopt_completed: true,
            verify_completed: true,
            applies_collision_policy: false,
        }
    }

    /// The "active torrent downloads" setting; the queue keeps every further torrent waiting.
    fn slot_capacity(&self) -> usize {
        self.slots.get()
    }

    fn attach(&self, scheduler: &rd_scheduler::SchedulerHandle) {
        let _ = self.scheduler.set(scheduler.clone());
    }

    async fn run(
        &self,
        file: &DownloadFile,
        package: &DownloadPackage,
        cancellation: CancellationToken,
        limits: rd_scheduler::RunLimits,
    ) -> Result<RunOutcome> {
        let network = self
            .scheduler
            .get()
            .map(|scheduler| scheduler.transfer_network(file, limits.address_policy));
        loop {
            if cancellation.is_cancelled() {
                return Ok(RunOutcome::Stopped);
            }
            match self
                .pass(file, package, network.as_ref(), &cancellation)
                .await?
            {
                Ended::With(outcome) => return Ok(outcome),
                // The settings changed and took a new engine: the same run goes on in it, from
                // the pieces that are verified, and nothing has failed (RD-1620-10).
                Ended::EngineReplaced => tracing::info!(
                    download_id = %file.id,
                    "torrent goes on in the rebuilt session"
                ),
            }
        }
    }
}

/// A torrent the session took, with the slot it lives in.
struct Added {
    session: Arc<librqbit::Session>,
    generation: u64,
    torrent_id: usize,
    handle: Arc<librqbit::ManagedTorrent>,
}

/// How one pass of a run through the engine ended.
enum Ended {
    /// The run is over.
    With(RunOutcome),
    /// A rebuild replaced the session under the run; it goes on in the new one.
    EngineReplaced,
}

/// The end of a run whose attempt failed.
fn failed(kind: FailureKind, code: &'static str, message: impl Into<String>) -> Ended {
    Ended::With(RunOutcome::Failed(Failure::coded(kind, code, message)))
}

/// A failure worth another attempt after `seconds`.
fn transient(seconds: u64) -> FailureKind {
    FailureKind::Transient {
        retry_after_seconds: Some(seconds),
    }
}

impl TorrentRunner {
    /// Takes the torrent through one session: added or taken up, checked, transferred.
    async fn pass(
        &self,
        file: &DownloadFile,
        package: &DownloadPackage,
        network: Option<&rd_scheduler::TransferNetwork>,
        cancellation: &CancellationToken,
    ) -> Result<Ended> {
        // Its files are being carried to another folder right now; added here, the torrent
        // would start writing into the folder that is being emptied (RD-1100-10). The claim
        // keeps a move from starting until the torrent is in the session and the registry; a
        // move that starts after that takes it out again as it does any running torrent.
        let Some(adding) = self.service.begin_add(file.id) else {
            return Ok(failed(
                transient(60),
                "torrent.relocation_running",
                "The torrent's files are being moved",
            ));
        };
        let Added {
            session,
            generation,
            torrent_id,
            handle,
        } = match self.add_to_session(file, package, network).await? {
            ControlFlow::Continue(added) => added,
            ControlFlow::Break(ended) => return Ok(ended),
        };
        let id_or_hash = librqbit::api::TorrentIdOrHash::Id(torrent_id);
        let info_hash = handle.info_hash().as_string();
        // Registered before the transfer starts so the API can reach a running torrent.
        self.service.inner.registry.write().await.register(
            file.id,
            torrent_id,
            info_hash.clone(),
            crate::registry::TorrentPhase::Downloading,
            generation,
        );
        drop(adding);
        if let Some(ended) = self
            .initialize(file, &session, &handle, id_or_hash, cancellation)
            .await
        {
            return Ok(ended);
        }
        // Every piece has been hashed now; a recheck asked for reports what it found.
        self.service.finish_recheck(file.id, &handle).await;
        if let Some(ended) = self
            .check_metadata(file, &session, &handle, id_or_hash, &info_hash)
            .await
        {
            return Ok(ended);
        }
        // A single file's name as librqbit wrote it; otherwise the torrent's name, which names
        // nothing on disk. The queue stores either as one plain name (RD-1540-05).
        let name = self
            .service
            .job_state(file.id)
            .await
            .metadata
            .as_ref()
            .and_then(crate::metadata::disk_name)
            .or_else(|| handle.name().filter(|name| !name.is_empty()))
            .unwrap_or_else(|| file.file_name.clone());
        if let Some(ended) = self
            .transfer(file, &session, &handle, id_or_hash, cancellation)
            .await
        {
            return Ok(ended);
        }
        let stats = handle.stats();
        let _ = self
            .service
            .inner
            .database
            .set_download_progress(file.id, stats.total_bytes, Some(stats.total_bytes))
            .await;
        let seed_limit = self
            .service
            .inner
            .settings
            .read()
            .await
            .torrent_max_active_seeds;
        if crate::seeding::seeds_after_download(&self.service, file.id).await {
            if !crate::seeding::begin(
                &self.service,
                &session,
                file.id,
                torrent_id,
                info_hash,
                generation,
            )
            .await
            {
                return Ok(Ended::EngineReplaced);
            }
            self.service
                .record_job_state(file.id, |state| state.seed.start(rd_core::Timestamp::now()))
                .await;
            // Past the seed limit, the supervisor ends the longest seed now (RD-1240-16).
            if seed_limit.is_some() {
                self.service.nudge_seeding();
            }
            return Ok(Ended::With(RunOutcome::Detached {
                state: DownloadState::Seeding,
            }));
        }
        let _ = session.delete(id_or_hash, false).await;
        self.service.inner.registry.write().await.forget(file.id);
        self.service.discard_stored_torrent_file(file).await;
        Ok(Ended::With(RunOutcome::Completed { final_name: name }))
    }

    /// Adds the row's torrent to the session, or takes up the one it holds; otherwise names
    /// what ends the pass first.
    async fn add_to_session(
        &self,
        file: &DownloadFile,
        package: &DownloadPackage,
        network: Option<&rd_scheduler::TransferNetwork>,
    ) -> Result<ControlFlow<Ended, Added>> {
        let (session, generation) = match self.service.session_slot().await {
            Ok(slot) => slot,
            Err(error) => {
                return Ok(ControlFlow::Break(failed(
                    transient(120),
                    "torrent.session_failed",
                    format!("torrent session could not be started: {error:#}"),
                )));
            }
        };
        tokio::fs::create_dir_all(&package.destination).await?;
        // Paused, or restored by a restart or a rebuild: nothing to add and, for a magnet,
        // nothing to resolve again.
        if let Some((torrent_id, handle)) = self.service.held_torrent(&session, file.id).await {
            return Ok(ControlFlow::Continue(Added {
                session,
                generation,
                torrent_id,
                handle,
            }));
        }
        let request = match self.service.request_for(file, network).await {
            Ok(request) => request,
            Err(failure) => {
                return Ok(ControlFlow::Break(Ended::With(RunOutcome::Failed(failure))));
            }
        };
        let options = self
            .service
            .add_options(file.id, &package.destination)
            .await;
        let replaced = session.cancellation_token();
        let added = tokio::select! {
            biased;
            () = replaced.cancelled() => return Ok(ControlFlow::Break(Ended::EngineReplaced)),
            added = self.service.add_to(&session, request, options) => added,
        };
        let response = match added {
            Ok(response) => response,
            Err(_) if replaced.is_cancelled() => {
                return Ok(ControlFlow::Break(Ended::EngineReplaced));
            }
            Err(error) => {
                return Ok(ControlFlow::Break(failed(
                    transient(300),
                    "torrent.add_failed",
                    format!("{error:#}"),
                )));
            }
        };
        let (torrent_id, handle) = match response {
            AddTorrentResponse::Added(id, handle) => (id, handle),
            AddTorrentResponse::AlreadyManaged(id, handle) => {
                // Another torrent's handle is never this row's: retried, and the other torrent
                // is left alone instead of being deleted as a mismatch (RD-1240-28).
                let expected = self.service.job_state(file.id).await.metadata;
                let expected = expected
                    .as_ref()
                    .map(|metadata| metadata.info_hash.as_str());
                if crate::adding::is_foreign(&handle.info_hash().as_string(), expected) {
                    return Ok(ControlFlow::Break(failed(
                        transient(30),
                        "torrent.add_failed",
                        "the session answered with another torrent",
                    )));
                }
                (id, handle)
            }
            AddTorrentResponse::ListOnly(_) => {
                return Ok(ControlFlow::Break(failed(
                    FailureKind::Permanent,
                    "torrent.add_failed",
                    "unexpected list-only response",
                )));
            }
        };
        Ok(ControlFlow::Continue(Added {
            session,
            generation,
            torrent_id,
            handle,
        }))
    }

    /// Waits for the metadata (magnets) and the initial file checks; `Some` ends the pass.
    async fn initialize(
        &self,
        file: &DownloadFile,
        session: &Arc<librqbit::Session>,
        handle: &Arc<librqbit::ManagedTorrent>,
        id_or_hash: librqbit::api::TorrentIdOrHash,
        cancellation: &CancellationToken,
    ) -> Option<Ended> {
        if let Some(ended) = self.start(file, session, handle).await {
            return Some(ended);
        }
        // Metadata (magnets) and initial file checks happen here; bail out on stop.
        tokio::select! {
            biased;
            () = cancellation.cancelled() => {
                self.service.stop_held(file.id, session, handle).await;
                return Some(Ended::With(RunOutcome::Stopped));
            }
            () = session.cancellation_token().cancelled() => return Some(Ended::EngineReplaced),
            result = handle.wait_until_initialized() => {
                if let Err(error) = result {
                    let _ = session.delete(id_or_hash, false).await;
                    // Out of the session, so out of the registry too (audit 1.9.1, TR-10).
                    self.service.inner.registry.write().await.forget(file.id);
                    return Some(failed(
                        transient(300),
                        "torrent.init_failed",
                        format!("{error:#}"),
                    ));
                }
            }
        }
        // A check that began while the torrent was paused leaves it paused.
        self.start(file, session, handle).await
    }

    /// Starts a torrent the session holds stopped; `Some` ends the pass.
    async fn start(
        &self,
        file: &DownloadFile,
        session: &Arc<librqbit::Session>,
        handle: &Arc<librqbit::ManagedTorrent>,
    ) -> Option<Ended> {
        let started = self.service.start_held(file.id, session, handle).await;
        let error = started.err()?;
        if session.cancellation_token().is_cancelled() {
            return Some(Ended::EngineReplaced);
        }
        Some(failed(
            transient(300),
            "torrent.transfer_failed",
            format!("{error:#}"),
        ))
    }

    /// Holds the session's metadata against the stored one and keeps a magnet's file tree;
    /// `Some` ends the pass.
    async fn check_metadata(
        &self,
        file: &DownloadFile,
        session: &Arc<librqbit::Session>,
        handle: &Arc<librqbit::ManagedTorrent>,
        id_or_hash: librqbit::api::TorrentIdOrHash,
        info_hash: &str,
    ) -> Option<Ended> {
        // The stored plan addresses files by index, which is only meaningful for the exact
        // metadata it was reviewed against. A different info hash means the source changed
        // underneath the row, so it is refused rather than applied to the wrong files.
        let state = self.service.job_state(file.id).await;
        if let Some(stored) = state.metadata.as_ref()
            && stored.info_hash != info_hash
        {
            let _ = session.delete(id_or_hash, false).await;
            self.service.inner.registry.write().await.forget(file.id);
            return Some(failed(
                FailureKind::Permanent,
                "torrent.metadata_mismatch",
                "The torrent metadata no longer matches the reviewed file list",
            ));
        }
        if state.metadata.is_none() {
            // A magnet only reveals its file tree here; store it so the detail view and a
            // later restart work from the same model as an uploaded `.torrent`.
            if let Some(metadata) = self.service.metadata_of(handle).await {
                self.service
                    .record_job_state(file.id, move |state| {
                        // Another control may have stored it meanwhile; that copy stays.
                        state.metadata.get_or_insert(metadata);
                    })
                    .await;
            }
        }
        self.service.name_trackers(file).await;
        None
    }

    /// Follows the transfer to its end, reporting progress; `Some` ends the pass before it.
    async fn transfer(
        &self,
        file: &DownloadFile,
        session: &Arc<librqbit::Session>,
        handle: &Arc<librqbit::ManagedTorrent>,
        id_or_hash: librqbit::api::TorrentIdOrHash,
        cancellation: &CancellationToken,
    ) -> Option<Ended> {
        let mut ticker = tokio::time::interval(PROGRESS_INTERVAL);
        loop {
            tokio::select! {
                biased;
                () = cancellation.cancelled() => {
                    // Pause keeps the torrent in the persisted session for a later resume.
                    self.service.stop_held(file.id, session, handle).await;
                    return Some(Ended::With(RunOutcome::Stopped));
                }
                () = session.cancellation_token().cancelled() => {
                    return Some(Ended::EngineReplaced);
                }
                result = handle.wait_until_completed() => {
                    if let Err(error) = result {
                        let _ = session.delete(id_or_hash, false).await;
                        self.service.inner.registry.write().await.forget(file.id);
                        return Some(failed(
                            transient(300),
                            "torrent.transfer_failed",
                            format!("{error:#}"),
                        ));
                    }
                    break;
                }
                _ = ticker.tick() => {
                    let stats = handle.stats();
                    if let Some(error) = stats.error {
                        let _ = session.delete(id_or_hash, false).await;
                        self.service.inner.registry.write().await.forget(file.id);
                        return Some(failed(
                            transient(300),
                            "torrent.transfer_failed",
                            error,
                        ));
                    }
                    let _ = self
                        .service
                        .inner
                        .database
                        .set_download_progress(file.id, stats.progress_bytes, Some(stats.total_bytes))
                        .await;
                    // Widens the selection once the open priority tier has finished.
                    self.service.advance_tiers(file.id, &stats.file_progress).await;
                }
            }
        }
        None
    }
}

#[cfg(test)]
#[path = "resume_tests.rs"]
mod resume_tests;
