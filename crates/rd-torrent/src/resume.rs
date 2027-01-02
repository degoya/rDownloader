//! Taking up a torrent the session already holds (RD-1620-10).
//!
//! A pause leaves its torrent in the session, and the session keeps "paused" across a restart
//! and a rebuild. Adding the torrent again answers "already managed" with the handle as it is,
//! so nothing started it: the row said "downloading" at 0 B/s and held its slot. Whoever takes a
//! torrent up — a run, a seed after a restart or a rebuild — therefore starts it here.
//!
//! Two parties may hold it back. While the kill switch is engaged the torrent joins what the
//! switch holds, and its release starts it. A stopped run leaves that list, so the release does
//! not start a torrent its user has paused.
//!
//! Starting once is not enough while the session still checks the files: a check that began for
//! a paused torrent ends paused, whatever was asked meanwhile. So it is asked again afterwards.

use std::sync::{Arc, atomic::Ordering};

use anyhow::{Context, Result};
use librqbit::{ManagedTorrent, ManagedTorrentState, Session, api::TorrentIdOrHash};
use rd_core::{DownloadId, DownloadState};

use crate::{
    ServiceInner, TorrentService,
    kill_switch::{self, SessionTorrent, Switched},
    registry::{TorrentEntry, TorrentPhase},
};

/// Whether the engine keeps the torrent stopped, or will once it has checked its files.
pub(crate) fn stands_still(handle: &ManagedTorrent) -> bool {
    handle.is_paused() || handle.with_state(|state| matches!(state, ManagedTorrentState::Paused(_)))
}

impl TorrentService {
    /// The row's torrent when `session` holds it already. Found by the stored info hash, so a
    /// magnet that was resolved once needs no peer to be resolved a second time.
    pub(crate) async fn held_torrent(
        &self,
        session: &Session,
        id: DownloadId,
    ) -> Option<(usize, Arc<ManagedTorrent>)> {
        let info_hash = self.job_state(id).await.metadata?.info_hash;
        let handle = session.get(TorrentIdOrHash::Hash(info_hash.parse().ok()?))?;
        Some((handle.id(), handle))
    }

    /// Starts a registered torrent that stands still; one that runs is left alone.
    pub(crate) async fn start_held(
        &self,
        id: DownloadId,
        session: &Arc<Session>,
        handle: &Arc<ManagedTorrent>,
    ) -> Result<()> {
        // Held across the start: the switch engages before it takes this lock and releases
        // before it takes it, so either it sees the torrent running or it finds it in the list.
        let mut held = self.inner.kill_switch_held.lock().await;
        if !stands_still(handle) {
            return Ok(());
        }
        if self.inner.kill_switch_engaged.load(Ordering::SeqCst) {
            held.insert(id);
            return Ok(());
        }
        held.remove(&id);
        match session.unpause(handle).await {
            Err(error) if stands_still(handle) => Err(error).context("start the torrent"),
            // Started by somebody else in between.
            Ok(()) | Err(_) => Ok(()),
        }
    }

    /// Stops the torrent of a run that was paused or cancelled; it stays in the session for a
    /// later resume, and the kill switch no longer starts it.
    pub(crate) async fn stop_held(
        &self,
        id: DownloadId,
        session: &Session,
        handle: &Arc<ManagedTorrent>,
    ) {
        let mut held = self.inner.kill_switch_held.lock().await;
        held.remove(&id);
        // Paused already, by the switch or a rebuild, is refused and is what was wanted.
        if let Err(error) = session.pause(handle).await {
            tracing::debug!(download_id = %id, %error, "torrent was not paused");
        }
    }

    /// Asks a seed to start once more when the check of its files is over, also when it is over
    /// already: it may have ended, paused, right after the seed was first asked to start.
    pub(crate) fn start_after_check(
        &self,
        id: DownloadId,
        session: Arc<Session>,
        handle: Arc<ManagedTorrent>,
    ) {
        let service = self.clone();
        tokio::spawn(async move {
            let replaced = session.cancellation_token().clone();
            let checked = tokio::select! {
                () = service.inner.shutdown.cancelled() => return,
                () = replaced.cancelled() => return,
                checked = handle.wait_until_initialized() => checked,
            };
            let started = match checked {
                Ok(()) => service.start_held(id, &session, &handle).await,
                Err(error) => Err(error),
            };
            if let Err(error) = started {
                tracing::warn!(download_id = %id, %error, "a seed could not be started");
            }
        });
    }

    /// Takes the seeds among `retired` up again in the engine that replaced theirs. A running
    /// download needs none of this: its run notices the change itself.
    pub(crate) fn take_up_seeds(&self, retired: Vec<(DownloadId, TorrentEntry)>) {
        let seeds: Vec<DownloadId> = retired
            .into_iter()
            .filter(|(_, entry)| entry.phase == TorrentPhase::Seeding)
            .map(|(id, _)| id)
            .collect();
        if seeds.is_empty() {
            return;
        }
        let service = self.clone();
        tokio::spawn(async move {
            for id in seeds {
                if let Err(error) = service.take_up_seed(id).await {
                    tracing::warn!(
                        download_id = %id,
                        error = %format!("{error:#}"),
                        "a seed could not be taken up in the rebuilt session"
                    );
                }
            }
        });
    }

    pub(crate) async fn take_up_seed(&self, id: DownloadId) -> Result<()> {
        self.settle_left_move(id)
            .await
            .context("settle the torrent's former move")?;
        // A move takes its seed up itself when it is over, and none begins meanwhile.
        let Some(_adding) = self.begin_add(id) else {
            return Ok(());
        };
        let Some(file) = self.inner.database.get_download(id).await? else {
            return Ok(());
        };
        // A run that has just ended is still "downloading" until the queue has booked it.
        if !matches!(
            file.state,
            DownloadState::Seeding | DownloadState::Downloading
        ) {
            return Ok(());
        }
        let package = self
            .inner
            .database
            .get_package(file.package_id)
            .await?
            .context("package not found")?;
        crate::seeding::resume(self, &file, &package).await
    }
}

impl TorrentService {
    /// Keeps what the torrents have verified, at the end of an orderly stop: the engine writes it
    /// every 16 MiB only, and the next start fetched the rest once more (RD-1780-02).
    ///
    /// Called once the queue has stopped its runs. What still runs, a seed, is held first, so
    /// nothing is verified behind the list that is written. Without an engine there is nothing.
    pub async fn keep_progress(&self) {
        let guard = self.inner.session.read().await;
        let Some(slot) = guard.as_ref() else {
            return;
        };
        let torrents = kill_switch::session_torrents(
            &slot.session,
            self.inner.registry.read().await.snapshot(),
        );
        let mut held = std::collections::HashSet::new();
        kill_switch::hold_torrents(&torrents, &mut held, "stop").await;
        keep_verified_pieces(&self.inner, &slot.session, &torrents).await;
    }
}

/// Writes which pieces the stopped `torrents` have to where the next session reads it.
///
/// The engine writes that list every 16 MiB and when it lets go of a torrent, which it has not
/// done yet when its successor starts; what was verified since would be fetched again. Written
/// in place, as the engine does, so a session that has to go on keeps its open file.
pub(crate) async fn keep_verified_pieces(
    inner: &ServiceInner,
    session: &Arc<Session>,
    torrents: &[(DownloadId, SessionTorrent)],
) {
    for (download_id, torrent) in torrents {
        if let Some(verified) = verified_pieces(session, torrent.handle()) {
            write_verified_pieces(inner, *download_id, &torrent.info_hash(), &verified).await;
        }
    }
}

/// Which pieces of the torrent are verified, one bit each. `None` while its files are still being
/// checked: nothing new was verified then.
pub(crate) fn verified_pieces(session: &Arc<Session>, handle: &ManagedTorrent) -> Option<Vec<u8>> {
    let api = librqbit::api::Api::new(Arc::clone(session), None);
    let (have, _) = api.api_dump_haves(TorrentIdOrHash::Id(handle.id())).ok()?;
    Some(have.as_raw_slice().to_vec())
}

/// Writes `verified` to where the engine looks for it when it next adds the torrent.
pub(crate) async fn write_verified_pieces(
    inner: &ServiceInner,
    download_id: DownloadId,
    info_hash: &str,
    verified: &[u8],
) {
    let path = crate::forget::session_folder(&inner.data_dir).join(format!("{info_hash}.bitv"));
    if let Err(error) = tokio::fs::write(&path, verified).await {
        tracing::warn!(%download_id, %error, "the verified pieces could not be kept for the next add");
    }
}
