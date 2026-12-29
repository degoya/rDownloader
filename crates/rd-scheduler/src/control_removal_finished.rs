//! Taking a finished package off the list the moment nothing is left to do for it (RD-1730-05).
//!
//! Unlike a removal somebody asked for, this one never stops anything: no file is cancelled, and
//! whatever still runs or is due wins. The rows go first here and the leftovers of files that
//! never finished after them, because only the transaction that deletes the rows decides whether
//! the package goes at all. A stop in between leaves such a leftover behind, and no finished file
//! is ever touched.

use std::path::Path;

use anyhow::Result;
use rd_core::{DownloadKind, PackageId};
use rd_db::PackageHold;

use super::{REMOVAL_REFUSAL, remove_empty_package_directory, remove_staging_file};
use crate::SchedulerHandle;

impl SchedulerHandle {
    /// Runs `removal`, which deletes the rows of the package `id` unless something still runs or
    /// is due for it, while every file of the package is held, and clears up after it. Answers
    /// what keeps the package, `None` once it is gone.
    ///
    /// The deletion is the caller's, so that whatever else it closes for the package is closed
    /// for that one transaction and not for the wait before it, which can take half a minute.
    pub async fn remove_finished_package(
        &self,
        id: PackageId,
        removal: impl Future<Output = Result<Option<PackageHold>>>,
    ) -> Result<Option<PackageHold>> {
        let Some(row) = self.database.get_package(id).await? else {
            return Ok(Some(PackageHold::NotFinished));
        };
        let files = self.database.downloads_for_package(id).await?;
        // Held, so that a worker still in the tail of its run and a move are through with a file
        // before its row goes, and the dispatcher starts none meanwhile.
        let mut held = Vec::with_capacity(files.len());
        for file in &files {
            if let Err(error) = self.hold(file.id, REMOVAL_REFUSAL).await {
                tracing::debug!(download_id = %file.id, %error, "a finished package stays: a file is in use");
                self.let_all_go(&held).await;
                return Ok(Some(PackageHold::Files));
            }
            held.push(file.id);
        }
        let answer = removal.await;
        if matches!(answer, Ok(None)) && !row.destination.is_empty() {
            for file in &files {
                let usenet_import = (file.kind == DownloadKind::Usenet)
                    .then_some(row.nzb_import_id)
                    .flatten();
                remove_staging_file(&row.destination, file, usenet_import).await;
            }
            if Path::new(&row.destination) != self.config.downloads_directory {
                let import_id = (row.kind == DownloadKind::Usenet)
                    .then_some(row.nzb_import_id)
                    .flatten();
                remove_empty_package_directory(&row.destination, import_id).await;
            }
        }
        self.let_all_go(&held).await;
        answer
    }

    async fn let_all_go(&self, held: &[rd_core::DownloadId]) {
        for id in held {
            self.let_go(*id).await;
        }
    }
}
