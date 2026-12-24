//! Hashing a torrent's data again when the user asks for it (RD-1100-10).
//!
//! librqbit 9.0.1 checks pieces only while it adds a torrent, and with fastresume on it then
//! trusts the bitfield it stored beside its session after a few spot checks. It has no call that
//! checks a torrent it already holds. A recheck therefore takes the torrent out of the session —
//! the stored bitfield goes with it — and adds it again, which hashes every piece:
//!
//! - a **seed** is added again at once, in place; a piece that no longer verifies is fetched
//!   again by the live torrent, and the seeding supervisor ends no seed while its data is
//!   incomplete;
//! - **any other row** is checked the next time the runner adds it; the REST layer stops and
//!   resumes a running one, so that next time is now.
//!
//! While a move carries the torrent's files a recheck is refused, and no move begins between the
//! two steps of one (RD-1660-06): added again at the old folder, the torrent would create there
//! anew what has just left.
//!
//! The request and its result are kept in the row's torrent state ([`TorrentRecheck`]), so the
//! panel can say what the check found.

use anyhow::{Context, Result};
use rd_core::{DownloadId, DownloadState, TorrentRecheck};

use crate::{TorrentError, TorrentService};

impl TorrentService {
    /// Asks for every piece of one torrent to be hashed again.
    ///
    /// `Ok(true)` when the check runs now — a seed, added again in place — and `Ok(false)` when
    /// it runs the next time the row starts.
    ///
    /// # Errors
    ///
    /// With [`crate::TorrentErrorKind::Relocating`] while the torrent's files are being moved.
    pub async fn recheck(&self, id: DownloadId) -> Result<bool> {
        // In a task of its own: a client that goes away drops its handler, and the seed would stay
        // out of the session.
        let service = self.clone();
        tokio::spawn(async move { service.recheck_now(id).await })
            .await
            .context("the recheck ended early")?
    }

    async fn recheck_now(&self, id: DownloadId) -> Result<bool> {
        self.settle_left_move(id)
            .await
            .context("settle the torrent's former move")?;
        let Some(_adding) = self.begin_add(id) else {
            return Err(TorrentError::relocating().into());
        };
        let file = self
            .inner
            .database
            .get_download(id)
            .await?
            .context("download not found")?;
        self.update_job_state(id, |state| {
            state.recheck = Some(TorrentRecheck::requested(rd_core::Timestamp::now()));
        })
        .await
        .context("record the recheck")?;
        let location = self.locate(id).await;
        let info_hash = location.info_hash().map(str::to_owned);
        self.forget_located(location).await;
        if let Some(info_hash) = info_hash {
            // The session drops it with the torrent; a failed write of its list is only logged
            // there, and a bitfield left behind would let the next add trust it again.
            drop_fastresume(&self.inner.data_dir, &info_hash).await;
        }
        if file.state != DownloadState::Seeding {
            return Ok(false);
        }
        let package = self
            .inner
            .database
            .get_package(file.package_id)
            .await?
            .context("package not found")?;
        crate::seeding::resume(self, &file, &package)
            .await
            .context("add the seed again")?;
        self.report_recheck(id);
        Ok(true)
    }

    /// Reports a pending recheck once the seed that was just added has been hashed.
    pub(crate) fn report_recheck(&self, id: DownloadId) {
        let service = self.clone();
        tokio::spawn(async move { service.report_when_checked(id).await });
    }

    /// Writes the result of a pending recheck from a torrent the engine has just checked.
    ///
    /// Called by the runner once a torrent is initialised, and for a seed by the task of
    /// [`Self::report_recheck`]. Nothing happens when no recheck is pending.
    pub(crate) async fn finish_recheck(&self, id: DownloadId, handle: &librqbit::ManagedTorrent) {
        let pending = |state: &rd_core::TorrentJobState| {
            state
                .recheck
                .as_ref()
                .is_some_and(TorrentRecheck::is_pending)
        };
        if !pending(&self.job_state(id).await) {
            return;
        }
        let stats = handle.stats();
        let (verified_bytes, total_bytes) = (stats.progress_bytes, stats.total_bytes);
        let edited = self
            .edit_job_state(id, move |state| {
                let recheck = state
                    .recheck
                    .as_mut()
                    .filter(|recheck| recheck.is_pending())?;
                recheck.finished_at = Some(rd_core::Timestamp::now());
                recheck.verified_bytes = verified_bytes;
                recheck.total_bytes = total_bytes;
                Some(())
            })
            .await;
        match edited {
            Ok(Some(_)) => tracing::info!(
                download_id = %id,
                verified_bytes,
                total_bytes,
                "torrent recheck finished"
            ),
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(download_id = %id, %error, "writing torrent state failed");
            }
        }
    }

    /// Waits until the seed that was just added has been hashed and reports it.
    async fn report_when_checked(&self, id: DownloadId) {
        let Some(entry) = self.inner.registry.read().await.get(id).cloned() else {
            return;
        };
        let Ok(session) = self.session().await else {
            return;
        };
        let Some(handle) = session.get(entry.handle()) else {
            return;
        };
        tokio::select! {
            () = self.inner.shutdown.cancelled() => {}
            result = handle.wait_until_initialized() => match result {
                Ok(()) => self.finish_recheck(id, &handle).await,
                Err(error) => {
                    tracing::warn!(download_id = %id, %error, "torrent recheck did not finish");
                }
            },
        }
    }
}

/// Removes the fastresume bitfield librqbit keeps for one torrent beside its session.
async fn drop_fastresume(data_dir: &std::path::Path, info_hash: &str) {
    let path = crate::forget::session_folder(data_dir).join(format!("{info_hash}.bitv"));
    if let Err(error) = tokio::fs::remove_file(&path).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(path = %path.display(), %error, "stored torrent bitfield could not be removed");
    }
}
