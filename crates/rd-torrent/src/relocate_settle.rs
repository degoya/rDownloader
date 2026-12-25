//! Settling a move that did not run to its end: finished or taken back, by what the package says, or
//! left for later while a drive is missing (RD-1670-03).

use anyhow::Result;
use rd_core::DownloadId;

use super::{
    Relocation,
    files::{Placed, torrent_files},
};
use crate::TorrentService;

impl TorrentService {
    /// Ends a move that did not run to its end the way the package says it went: finished when
    /// it already names the new folder, taken back with `reason` otherwise.
    ///
    /// Read from the package rather than from the error at hand, because a commit whose answer
    /// was lost may still have been written. `false` when it has to wait for a drive.
    pub(super) async fn settle(&self, relocation: &Relocation, reason: &str) -> Result<bool> {
        let committed = self
            .inner
            .database
            .get_package(relocation.package_id)
            .await?
            .is_some_and(|package| package.destination == relocation.journal.to);
        self.settle_as(relocation, committed, &Placed::new(), reason)
            .await
    }

    /// [`Self::settle`] for a caller that knows whether the package names the new folder; `placed` is
    /// what this process put there.
    pub(super) async fn settle_as(
        &self,
        relocation: &Relocation,
        committed: bool,
        placed: &Placed,
        reason: &str,
    ) -> Result<bool> {
        if !relocation.both_drives(committed).await? {
            self.leave_for_later(relocation, committed, reason).await?;
            return Ok(false);
        }
        if committed {
            self.finish(relocation, placed).await?;
        } else {
            self.take_back(relocation, reason).await?;
        }
        Ok(true)
    }

    /// The drive the torrent is not on is missing. The torrent goes on from its own; the journal
    /// stays, and [`crate::seeding::resume`] has the supervisor look again.
    async fn leave_for_later(
        &self,
        relocation: &Relocation,
        committed: bool,
        reason: &str,
    ) -> Result<()> {
        let (id, journal) = (relocation.id, &relocation.journal);
        // Once, and not with every pass while the torrent runs.
        if self.inner.registry.read().await.get(id).is_none() {
            let left = if committed {
                &journal.from
            } else {
                &journal.to
            };
            tracing::warn!(download_id = %id, folder = %left, "a torrent move waits for the drive that is not mounted; its copies there are removed when it is back");
            if committed {
                // As at the end of a move: a restored entry would seed from the old folder.
                self.forget(id).await;
            }
        }
        if !committed {
            // The drive went while the files were copied: what was put below its mount point since.
            self.bring_back(relocation).await?;
            let reason = format!(
                "{reason}; the copy in {} is removed when its drive is back",
                journal.to
            );
            self.edit_job_state(id, move |state| {
                if state.relocation_error.is_some() {
                    return None;
                }
                state.relocation_error = Some(reason);
                Some(())
            })
            .await?;
        }
        Ok(())
    }

    /// Finishes or takes back every move a stop interrupted, before the seeds are taken up
    /// again: finished when the package already names the new folder, taken back otherwise.
    pub(crate) async fn resolve_relocations(&self) -> Result<()> {
        for (id, state) in self.inner.database.all_download_torrent_states().await? {
            if state.relocation.is_some()
                && let Err(error) = self.settle_left_move(id).await
            {
                tracing::warn!(download_id = %id, %error, "interrupted torrent move could not be resolved");
            }
        }
        Ok(())
    }

    /// Settles a move of this torrent that stopped half way, before the torrent is added: its files
    /// may be in either folder. Nothing when there is none, or while a move runs. A move that waits for
    /// a drive the torrent does not need is no error: the torrent may be added.
    pub(crate) async fn settle_left_move(&self, id: DownloadId) -> Result<()> {
        if self.job_state(id).await.relocation.is_none()
            || self.inner.gates.begin_relocation(id).is_err()
        {
            return Ok(());
        }
        let hold = self.hold(id);
        let settled = self.settle_journal(id).await;
        hold.end();
        settled.map(|_| ())
    }

    /// [`Self::settle_left_move`] for a caller that holds the gate of a move; `false` when one still
    /// waits for a drive.
    pub(super) async fn settle_journal(&self, id: DownloadId) -> Result<bool> {
        let state = self.job_state(id).await;
        let Some(journal) = state.relocation.clone() else {
            return Ok(true);
        };
        let Some(file) = self.inner.database.get_download(id).await? else {
            return Ok(true);
        };
        let relocation = Relocation {
            id,
            package_id: file.package_id,
            journal,
            files: torrent_files(&state)?,
            drives: state.relocation_drives,
        };
        self.settle(&relocation, "the move was interrupted by a stop")
            .await
    }
}
