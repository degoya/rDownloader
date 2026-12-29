//! Removing a job, resetting it and discarding what it wrote, with the staging and scratch
//! files those leave behind.

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use rd_core::{DownloadFile, DownloadId, DownloadState, StorageRootId};
use rd_db::StoreError;
use rd_files::StorageRoot;

use super::{
    NzbDropped,
    scratch::{discard_scratch_files, scratch_files},
};
use crate::SchedulerHandle;

#[path = "control_removal_finished.rs"]
mod finished;

/// Why a removal is refused while a worker holds the row.
const REMOVAL_REFUSAL: &str = "active download must be paused or cancelled before removal";

/// What a removal needs once its row is gone, read while the row was still there.
struct StagedRemoval {
    current: DownloadFile,
    /// The package the row belonged to, when it has a folder.
    package: Option<rd_core::DownloadPackage>,
    usenet_import: Option<rd_core::NzbImportId>,
}

impl SchedulerHandle {
    /// Removes an inactive queue entry and its incomplete staging file, and with a finished one
    /// the mirrors that waited beside it (RD-1650-11).
    pub async fn remove(&self, id: DownloadId) -> Result<()> {
        self.remove_many(&[id]).await.into_iter().collect()
    }

    /// [`Self::remove`] for many rows (RD-1120-17): the checks, the holds and the staging
    /// files row by row, the rows themselves in one writer transaction instead of one each, the
    /// mirrors that go with a finished one included. One answer per id, in order; a refused row
    /// leaves the others to go ahead, and a second mention of an id finds its row gone.
    pub async fn remove_many(&self, ids: &[DownloadId]) -> Vec<Result<()>> {
        let mut outcomes = Vec::with_capacity(ids.len());
        let mut staged: Vec<(usize, StagedRemoval)> = Vec::new();
        for &id in ids {
            match self.stage_removal(id, &staged).await {
                Ok(entry) => {
                    staged.push((outcomes.len(), entry));
                    outcomes.push(Ok(()));
                }
                Err(error) => outcomes.push(Err(error)),
            }
        }
        if staged.is_empty() {
            return outcomes;
        }
        let rows: Vec<_> = staged.iter().map(|(_, entry)| &entry.current).collect();
        let answers = match self.delete_with_mirrors(ids, &rows).await {
            Ok(answers) => answers,
            // The transaction failed as a whole: no row of the batch is gone.
            Err(error) => {
                let message = format!("{error:#}");
                staged
                    .iter()
                    .map(|_| Err(anyhow::anyhow!(message.clone())))
                    .collect()
            }
        };
        let mut directories_done = Vec::new();
        for ((index, entry), answer) in staged.into_iter().zip(answers) {
            let id = entry.current.id;
            let answer = match answer {
                Ok(()) => {
                    self.pass_the_turn_on(&entry.current).await;
                    self.after_removal(entry, &mut directories_done).await
                }
                Err(error) => Err(error),
            };
            if let Some(slot) = outcomes.get_mut(index) {
                *slot = answer;
            }
            self.let_go(id).await;
        }
        outcomes
    }

    /// One row of [`Self::remove_many`] up to its delete: checked, held and its staging file
    /// gone. The hold is let go again when this refuses.
    async fn stage_removal(
        &self,
        id: DownloadId,
        staged: &[(usize, StagedRemoval)],
    ) -> Result<StagedRemoval> {
        if staged.iter().any(|(_, entry)| entry.current.id == id) {
            bail!(StoreError::not_found("download not found"));
        }
        let current = self.removable(id).await?;
        self.hold(id, REMOVAL_REFUSAL).await?;
        match self.clear_staging(current).await {
            Ok(entry) => Ok(entry),
            Err(error) => {
                self.let_go(id).await;
                Err(error)
            }
        }
    }

    /// The row `id` names, once nothing works on it any more; refused while something does.
    async fn removable(&self, id: DownloadId) -> Result<DownloadFile> {
        let mut current = self
            .database
            .get_download(id)
            .await?
            .context(StoreError::not_found("download not found"))?;
        // A Usenet file waiting for its set's PAR2 verdict (RD-108-24) is `Verifying` with no
        // worker behind it: nothing is running that could be stopped first, and it cannot be
        // paused, so asking for a cancel before the removal would leave it undeletable.
        if current.state == DownloadState::Verifying
            && !self.active.lock().await.tokens.contains_key(&id)
        {
            if let Err(error) = self
                .database
                .transition_download(id, DownloadState::Cancelled)
                .await
            {
                // The verdict may have been taken in between; the row is read again below.
                tracing::debug!(download_id = %id, %error, "waiting row was not cancelled");
            }
            current = self
                .database
                .get_download(id)
                .await?
                .context(StoreError::not_found("download not found"))?;
        }
        if current.state.is_working() {
            bail!(StoreError::wrong_state(REMOVAL_REFUSAL));
        }
        Ok(current)
    }

    /// Deletes the row's incomplete staging file and keeps what the removal needs afterwards.
    async fn clear_staging(&self, current: DownloadFile) -> Result<StagedRemoval> {
        let package = self
            .database
            .get_package(current.package_id)
            .await?
            .filter(|package| !package.destination.is_empty());
        let usenet_import = package.as_ref().and_then(|package| {
            (current.kind == rd_core::DownloadKind::Usenet)
                .then_some(package.nzb_import_id)
                .flatten()
        });
        if let Some(package) = &package {
            remove_staging_file(&package.destination, &current, usenet_import).await;
        }
        Ok(StagedRemoval {
            current,
            package,
            usenet_import,
        })
    }

    /// What follows a deleted row: the package folder goes once the package has.
    /// `directories_done` names the packages whose folder a batch already looked at, so many
    /// files of one package look once.
    async fn after_removal(
        &self,
        staged: StagedRemoval,
        directories_done: &mut Vec<rd_core::PackageId>,
    ) -> Result<()> {
        let StagedRemoval {
            package,
            usenet_import,
            ..
        } = staged;
        // The package row disappears with its last file; only then may its directory go, and
        // only while it is empty — data the user kept there stays untouched.
        if let Some(package) = package
            && !directories_done.contains(&package.id)
            && Path::new(&package.destination) != self.config.downloads_directory
            && self.database.get_package(package.id).await?.is_none()
        {
            directories_done.push(package.id);
            remove_empty_package_directory(&package.destination, usenet_import).await;
        }
        Ok(())
    }

    /// Discards everything a job produced and puts it back at the start of the queue.
    ///
    /// `delete_completed_files` decides whether a finished payload goes with it. Keeping it
    /// means the fresh attempt lands beside it under a collision-free name instead of
    /// overwriting it, which is what somebody who resets to get a second copy expects.
    ///
    /// Nothing has to be started afterwards: the supervisor picks up a `queued` row by itself.
    pub async fn reset(&self, id: DownloadId, delete_completed_files: bool) -> Result<()> {
        let current = self
            .database
            .get_download(id)
            .await?
            .context(StoreError::not_found("download not found"))?;
        if current.state.is_working() {
            bail!(StoreError::wrong_state(
                "active download must be paused or cancelled before it can be reset"
            ));
        }
        // Asked before anything is deleted: the store refuses the same row in
        // `reset_download`, but only after `discard_unfinished` and `delete_completed_files`
        // had taken the file a refused reset leaves behind (re-audit 1.9.1, RA-DB-01).
        if current.kind == rd_core::DownloadKind::Usenet && current.nzb_file_id.is_none() {
            bail!(NzbDropped);
        }
        // Held until the row is written back, and then let go: the pause or cancel that made
        // this reset legal left a stop reason too, and the dispatcher skips every id that has
        // one, so a reason that outlived the reset kept the `queued` row from ever starting.
        self.while_held(
            id,
            "active download must be paused or cancelled before it can be reset",
            async {
                let package = self.database.get_package(current.package_id).await?;
                // Only the row's own payload (RD-1540-05): a row that never finished carries a
                // name that may be a stranger's file.
                if let Some(package) = self.discard_unfinished(&current, package.as_ref()).await?
                    && delete_completed_files
                    && let Some(payload) = self
                        .payload(&current, Path::new(&package.destination))
                        .await?
                    && let Err(error) = payload.remove().await
                {
                    tracing::warn!(download_id = %id, %error, "finished file was not discarded");
                }
                self.database.reset_download(id).await?;
                anyhow::Ok(())
            },
        )
        .await
    }

    /// Deletes what an unfinished, stopped job has written so far, ahead of its removal.
    ///
    /// [`Self::remove`] already takes the staging file; this adds the scratch files an external
    /// tool leaves beside the target, by the rule a reset uses, for the removal that was asked
    /// to throw the work away (RD-180-21). The row stays: data first, row last, so a crash in
    /// between leaves a row that knows less data, never data that no row knows. A finished
    /// payload is not touched, and a job that is still running is refused like a removal is.
    pub async fn discard_partial(&self, id: DownloadId) -> Result<()> {
        self.discard_data(id, false).await
    }

    /// [`Self::discard_partial`], and a finished payload in the package folder goes too: the
    /// removal that was asked to throw a failed package away whole, with the parts that did
    /// finish (a corrupt Usenet set's single RAR volumes). Only the row's own payload, and only
    /// below its package folder (RD-1540-05); a torrent's is its file list (RD-1540-06).
    pub async fn discard_all(&self, id: DownloadId) -> Result<()> {
        self.discard_data(id, true).await
    }

    async fn discard_data(&self, id: DownloadId, with_payload: bool) -> Result<()> {
        let current = self
            .database
            .get_download(id)
            .await?
            .context(StoreError::not_found("download not found"))?;
        const REFUSAL: &str =
            "active download must be paused or cancelled before its data is discarded";
        if current.state.is_working() {
            bail!(StoreError::wrong_state(REFUSAL));
        }
        self.while_held(id, REFUSAL, async {
            let package = self.database.get_package(current.package_id).await?;
            if let Some(package) = self.discard_unfinished(&current, package.as_ref()).await?
                && with_payload
                && let Some(payload) = self
                    .payload(&current, Path::new(&package.destination))
                    .await?
            {
                payload.remove().await?;
            }
            anyhow::Ok(())
        })
        .await
    }

    /// The staging file and the tool scratch files of one job, shared by a reset, a package
    /// reset and [`Self::discard_partial`]. `package` is the job's own, read by the caller;
    /// answered back when the job writes into a folder of it.
    pub(super) async fn discard_unfinished<'a>(
        &self,
        current: &DownloadFile,
        package: Option<&'a rd_core::DownloadPackage>,
    ) -> Result<Option<&'a rd_core::DownloadPackage>> {
        let id = current.id;
        let Some(package) = package.filter(|package| !package.destination.is_empty()) else {
            return Ok(None);
        };
        let usenet_import = (current.kind == rd_core::DownloadKind::Usenet)
            .then_some(package.nzb_import_id)
            .flatten();
        let removal = match (usenet_import, current.nzb_file_id) {
            (Some(import_id), Some(file_id)) => {
                remove_usenet_part_file(&package.destination, import_id, file_id).await
            }
            _ => remove_part_file(&package.destination, id).await,
        };
        if let Err(error) = removal {
            tracing::warn!(download_id = %id, %error, "incomplete staging file was not discarded");
        }
        // Looked for first: most jobs left none, and then nobody else's files are of interest.
        let found = match scratch_files(&package.destination, current).await {
            Ok(found) => found,
            Err(error) => {
                tracing::warn!(download_id = %id, %error, "leftover scratch files were not discarded");
                return Ok(Some(package));
            }
        };
        if found.is_empty() {
            return Ok(Some(package));
        }
        let neighbours = self.files_beside(package, id).await?;
        if let Err(error) = discard_scratch_files(current, &found, &neighbours).await {
            tracing::warn!(download_id = %id, %error, "leftover scratch files were not discarded");
        }
        Ok(Some(package))
    }

    /// The files other downloads have in the package's folder, whichever way their packages name
    /// it (RD-1650-04).
    async fn files_beside(
        &self,
        package: &rd_core::DownloadPackage,
        id: DownloadId,
    ) -> Result<Vec<rd_db::FolderFile>> {
        let mut files = self.database.folder_files(&package.destination, id).await?;
        let mut asked = std::collections::HashSet::from([PathBuf::from(&package.destination)]);
        let neighbours = self
            .database
            .folder_neighbours(package.id, Path::new(&package.destination))
            .await?;
        for neighbour in neighbours {
            if asked.insert(neighbour.folder.clone()) {
                let folder = neighbour.folder.to_string_lossy();
                files.extend(self.database.folder_files(&folder, id).await?);
            }
        }
        Ok(files)
    }
}

/// Opens the package destination for cleanup, or `None` when it no longer exists.
///
/// Deliberately not `StorageRoot::create`: removing a download must never recreate a
/// destination the user has already moved away.
pub(super) async fn open_destination(destination: &str) -> Result<Option<StorageRoot>> {
    StorageRoot::open_existing(
        StorageRootId::new(),
        "download destination".to_owned(),
        Path::new(destination).to_owned(),
    )
    .await
}

/// The staging directory a file of this kind writes its `.part` into.
fn staging_of(root: &StorageRoot, import_id: Option<rd_core::NzbImportId>) -> Result<PathBuf> {
    match import_id {
        Some(import_id) => root.resolve(Path::new(&format!(".rdownloader-{import_id}"))),
        None => root.resolve(Path::new(".rdownloader")),
    }
}

pub(crate) async fn remove_part_file(destination: &str, id: DownloadId) -> Result<()> {
    let Some(root) = open_destination(destination).await? else {
        return Ok(());
    };
    let staging = staging_of(&root, None)?;
    let part = staging.join(format!("{id}.part"));
    remove_file_if_present(&part).await?;
    for note in crate::part_progress::notes_of(&part) {
        remove_file_if_present(&note).await?;
    }
    Ok(())
}

/// Takes the staging file of a row that is removed; one that will not go is said in the log.
async fn remove_staging_file(
    destination: &str,
    current: &DownloadFile,
    usenet_import: Option<rd_core::NzbImportId>,
) {
    let removal = match (usenet_import, current.nzb_file_id) {
        (Some(import_id), Some(file_id)) => {
            remove_usenet_part_file(destination, import_id, file_id).await
        }
        _ => remove_part_file(destination, current.id).await,
    };
    if let Err(error) = removal {
        tracing::warn!(download_id = %current.id, %error, "incomplete staging file was not removed");
    }
}

async fn remove_usenet_part_file(
    destination: &str,
    import_id: rd_core::NzbImportId,
    file_id: rd_core::NzbFileId,
) -> Result<()> {
    let Some(root) = open_destination(destination).await? else {
        return Ok(());
    };
    let staging = staging_of(&root, Some(import_id))?;
    remove_file_if_present(&staging.join(format!("{file_id}.part"))).await
}

pub(super) async fn remove_file_if_present(path: &Path) -> Result<()> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Drops the staging directory and the package directory once the package's last file is
/// gone — but only while they are empty, so downloaded data is never touched.
pub(super) async fn remove_empty_package_directory(
    destination: &str,
    import_id: Option<rd_core::NzbImportId>,
) {
    let root = match open_destination(destination).await {
        Ok(Some(root)) => root,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(path = %destination, %error, "package directory was not inspected");
            return;
        }
    };
    if let Ok(staging) = staging_of(&root, import_id) {
        crate::finish::remove_if_empty(&staging).await;
    }
    crate::finish::remove_if_empty(root.path()).await;
}
