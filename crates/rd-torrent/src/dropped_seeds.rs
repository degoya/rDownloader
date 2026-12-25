//! Seeds that are out of the engine although their row says "seeding" (RD-1630-06).
//!
//! Taking a seed up can fail after its torrent has left the session: a changed tracker list takes
//! it out and adds it again, and a rebuild replaces the session as a whole. The supervisor goes by
//! the registry, which has no entry for such a seed, so it stayed "seeding" without uploading
//! until the next start. [`crate::seeding::resume`] therefore notes every seed it could not take
//! up, and the supervisor tries those again at each pass.
//!
//! The torrent itself is kept beside that, from the moment it is taken out until it is added
//! again: a magnet needs no peer to be resolved a second time.

use std::{
    collections::{HashMap, HashSet},
    sync::{Mutex, MutexGuard, PoisonError},
};

use rd_core::{DownloadId, DownloadState};

use crate::{TorrentService, registry::TorrentPhase};

/// What is known of the seeds that are out of the engine, and of torrents about to come back.
#[derive(Default)]
pub(crate) struct DroppedSeeds {
    waiting: Mutex<HashSet<DownloadId>>,
    torrents: Mutex<HashMap<DownloadId, Vec<u8>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl DroppedSeeds {
    /// The seed could not be taken up; the next pass tries it again.
    pub(crate) fn wait(&self, id: DownloadId) {
        lock(&self.waiting).insert(id);
    }

    /// The seed was taken up, or its row is gone.
    pub(crate) fn settle(&self, id: DownloadId) {
        lock(&self.waiting).remove(&id);
    }

    /// Keeps the torrent the session is about to let go of.
    pub(crate) fn keep_torrent(&self, id: DownloadId, torrent: Vec<u8>) {
        lock(&self.torrents).insert(id, torrent);
    }

    /// The torrent the session let go of and has not been given back.
    pub(crate) fn torrent(&self, id: DownloadId) -> Option<Vec<u8>> {
        lock(&self.torrents).get(&id).cloned()
    }

    /// The torrent is back in the session, or gone for good.
    pub(crate) fn drop_torrent(&self, id: DownloadId) {
        lock(&self.torrents).remove(&id);
    }

    /// Hands out every waiting seed. One that fails again is noted again, so none is tried twice
    /// at a time.
    fn take_waiting(&self) -> Vec<DownloadId> {
        lock(&self.waiting).drain().collect()
    }
}

impl TorrentService {
    /// Tries the seeds that are out of the engine again; nothing when there are none.
    ///
    /// In a task of its own: adding a torrent may take long, and the limits of the seeds that run
    /// do not wait for it.
    pub(crate) fn retry_dropped_seeds(&self) {
        let waiting = self.inner.dropped_seeds.take_waiting();
        if waiting.is_empty() {
            return;
        }
        let service = self.clone();
        tokio::spawn(async move {
            // One attempt to have a session, not one for each seed.
            if let Err(error) = service.session().await {
                tracing::debug!(%error, "no session yet for the seeds that wait for one");
                for id in waiting {
                    service.inner.dropped_seeds.wait(id);
                }
                return;
            }
            for id in waiting {
                service.retry_dropped_seed(id).await;
            }
        });
    }

    async fn retry_dropped_seed(&self, id: DownloadId) {
        let phase = {
            let registry = self.inner.registry.read().await;
            registry.get(id).map(|entry| entry.phase)
        };
        // Downloading again, by a run that has its torrent.
        if phase == Some(TorrentPhase::Downloading) {
            return;
        }
        let state = match self.inner.database.get_download(id).await {
            Ok(Some(file)) => file.state,
            Ok(None) => return,
            Err(error) => {
                tracing::debug!(download_id = %id, %error, "a waiting seed could not be read");
                self.inner.dropped_seeds.wait(id);
                return;
            }
        };
        match state {
            DownloadState::Seeding => {}
            // A run whose end is not booked yet, or a new one that has no torrent yet.
            DownloadState::Downloading => {
                self.inner.dropped_seeds.wait(id);
                return;
            }
            _ => return,
        }
        match self.take_up_seed(id).await {
            // It seeds already, and only its former move waits for a drive.
            Ok(()) if phase.is_some() => {}
            Ok(()) => tracing::info!(download_id = %id, "a seed is taken up again"),
            Err(error) => {
                // Said once as a warning by whoever failed first.
                tracing::debug!(
                    download_id = %id,
                    error = %format!("{error:#}"),
                    "a seed could not be taken up again yet"
                );
                // Also when the row could not be read, which `resume` never got to see.
                self.inner.dropped_seeds.wait(id);
            }
        }
    }
}
