//! Database facade for removing, pausing and resuming many queue rows in one writer transaction
//! (RD-1120-17, RD-1250-08).

use anyhow::Result;
use rd_core::DownloadId;

use crate::{Database, commands::DownloadsCommand, writer};

impl Database {
    /// [`Self::delete_download`] for many rows in one writer transaction (RD-1120-17).
    ///
    /// One answer per id, in order: a row that is gone or still working is refused on its own
    /// and the others are removed. Only the vaulted material of a removed row is forgotten, and
    /// the archive passwords are swept once for the whole batch.
    ///
    /// # Errors
    ///
    /// When the transaction itself fails; then no row of the batch was removed.
    pub async fn delete_downloads(&self, ids: Vec<DownloadId>) -> Result<Vec<Result<()>>> {
        self.delete_downloads_with_mirrors(ids, Vec::new()).await
    }

    /// [`Self::delete_downloads`], and with a finished row the mirrors that waited beside it
    /// (RD-1650-11): `mirrors` pairs each finished row with one of them.
    ///
    /// A mirror goes in the same transaction and is named in the same event, but only when its
    /// finished row went and it still waits, failed or was cancelled; it has no answer of its
    /// own.
    ///
    /// # Errors
    ///
    /// When the transaction itself fails; then no row of the batch was removed.
    pub async fn delete_downloads_with_mirrors(
        &self,
        ids: Vec<DownloadId>,
        mirrors: Vec<(DownloadId, DownloadId)>,
    ) -> Result<Vec<Result<()>>> {
        let mut references = Vec::with_capacity(ids.len());
        for &id in &ids {
            references.push(self.vaulted_references(id).await);
        }
        let mut mirror_references = Vec::with_capacity(mirrors.len());
        for &(_, mirror) in &mirrors {
            mirror_references.push((mirror, self.vaulted_references(mirror).await));
        }
        let (outcomes, mirrors_gone) =
            writer::request(&self.writer, |reply| DownloadsCommand::DeleteDownloads {
                ids,
                mirrors,
                reply,
            })
            .await?;
        let released = references
            .into_iter()
            .zip(&outcomes)
            .filter(|(_, outcome)| outcome.is_ok())
            .flat_map(|(references, _)| references)
            .chain(
                mirror_references
                    .into_iter()
                    .filter(|(mirror, _)| mirrors_gone.contains(mirror))
                    .flat_map(|(_, references)| references),
            )
            .collect();
        self.forget_secrets(released).await;
        self.sweep_archive_passwords().await;
        Ok(outcomes)
    }

    /// Pauses every waiting row of `ids` — `queued` or `retry_wait` — in one transaction, with
    /// one `download.state` event for the rows that moved.
    ///
    /// One answer per id, in order: `true` for a row that moved, `false` for a row in any other
    /// state, left as it was as the single pause leaves it, and a refusal for a row that is
    /// gone.
    ///
    /// # Errors
    ///
    /// When the transaction itself fails; then no row of the batch moved.
    pub async fn pause_downloads(&self, ids: Vec<DownloadId>) -> Result<Vec<Result<bool>>> {
        writer::request(&self.writer, |reply| DownloadsCommand::PauseDownloads {
            ids,
            reply,
        })
        .await
    }

    /// Queues the rows of `ids` again in one transaction, with one `download.state` event for
    /// the rows that moved: a failed row with a fresh retry budget, as
    /// [`Self::retry_failed_download`] gives it, any other by the ordinary transition, refused
    /// on its own where the state does not allow it.
    ///
    /// `false` names a waiting mirror, left as it was: its resume stands its siblings down
    /// first, which is the scheduler's single resume to do.
    ///
    /// # Errors
    ///
    /// When the transaction itself fails; then no row of the batch moved.
    pub async fn resume_downloads(&self, ids: Vec<DownloadId>) -> Result<Vec<Result<bool>>> {
        writer::request(&self.writer, |reply| DownloadsCommand::ResumeDownloads {
            ids,
            reply,
        })
        .await
    }
}
