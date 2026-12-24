//! A full reset of a failed package (RD-1390-07): everything the package demonstrably put on
//! disk goes, and the package stands in the queue as the LinkGrabber handed it over.
//!
//! Data first, rows last, as every reset and removal here: a stop in between leaves rows that
//! know less data than they say, never data that no row knows - and a package that still reads
//! as failed, so the same reset can be asked again and finishes it.

use std::{
    collections::BTreeSet,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use rd_core::{DownloadFile, DownloadPackage, DownloadState, PackageId, PackageState};
use rd_db::StoreError;
use rd_files::ClaimedFiles;

use super::{
    NzbDropped,
    payload::{is_anothers, resolves_inside},
    removal::{remove_empty_package_directory, remove_file_if_present},
};
use crate::SchedulerHandle;

/// Why a package reset is refused while one of its files is at work or seeding.
const REFUSAL: &str = "running downloads must be paused or cancelled before the package is reset";

/// A package reset refused because nothing of the package failed.
///
/// The reset deletes finished files too, so it is offered for a failed package only: one with
/// a failed or blocked file, or whose post-processing failed. A type of its own so the
/// interface can say so instead of "pause it first".
#[derive(Debug)]
pub struct PackageNotFailed;

impl std::fmt::Display for PackageNotFailed {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(
            "only a package with a failed or blocked file, or whose post-processing failed, can be reset whole",
        )
    }
}

impl std::error::Error for PackageNotFailed {}

/// What a package reset came to.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PackageReset {
    /// The files that are queued again.
    pub files: usize,
    /// The folders of its unpacks that stay, below the package folder: something is in them that
    /// is not recorded as unpacked.
    pub kept_folders: Vec<String>,
}

impl SchedulerHandle {
    /// Resets a failed package whole: every file's staging, scratch and finished data, its
    /// Usenet files' assembled outputs and - with `delete_extracted` - the entries its unpacks
    /// created are deleted, then its empty folder; every file is `queued` again from zero and
    /// the package's own outcome is cleared. What the LinkGrabber chose stays.
    ///
    /// Refused before anything is deleted while a file is at work or seeding
    /// ([`StoreError::wrong_state`]), when nothing of the package failed ([`PackageNotFailed`])
    /// and when a Usenet file lost its NZB ([`NzbDropped`]). Only what the package provably
    /// produced is deleted: a file somebody else keeps in a shared folder or put into an unpacked
    /// one stays, and that folder with it ([`PackageReset::kept_folders`]).
    pub async fn reset_package(
        &self,
        package_id: PackageId,
        delete_extracted: bool,
    ) -> Result<PackageReset> {
        let package = self
            .database
            .get_package(package_id)
            .await?
            .context(StoreError::not_found("package not found"))?;
        let files = self.database.downloads_for_package(package_id).await?;
        refuse(&package, &files)?;
        // Every file held, so the dispatcher starts none of them while its data goes, and let
        // go once the rows are written back.
        let mut held = Vec::with_capacity(files.len());
        let mut outcome = Ok(PackageReset::default());
        for file in &files {
            if let Err(error) = self.hold(file.id, REFUSAL).await {
                outcome = Err(error);
                break;
            }
            held.push(file.id);
        }
        if outcome.is_ok() {
            outcome = self.reset_held_package(&package, delete_extracted).await;
        }
        for id in held {
            self.let_go(id).await;
        }
        outcome
    }

    /// The part of [`Self::reset_package`] that runs while every file is held.
    async fn reset_held_package(
        &self,
        package: &DownloadPackage,
        delete_extracted: bool,
    ) -> Result<PackageReset> {
        // Asked again under the holds: a file may have started in between.
        let files = self.database.downloads_for_package(package.id).await?;
        refuse(package, &files)?;
        let plan = self.database.package_reset_plan(package.id).await?;
        let current = self.database.get_package(package.id).await?;
        let folder = Path::new(&package.destination);
        // Before anything is deleted: without an answer nothing is.
        let neighbours = self
            .database
            .packages_with_files_in(package.id, folder)
            .await?;
        let others = ClaimedFiles::new(self.database.files_of_neighbours(&neighbours).await?);
        for file in &files {
            let in_folder = self
                .discard_unfinished(file, current.as_ref())
                .await?
                .is_some();
            // Only a finished file is in its final place under its own name: before that the
            // name may still be a stranger's the collision rule moves it away from. A torrent's
            // payload is its file list (RD-1540-05, RD-1540-06).
            if in_folder && let Some(payload) = self.payload(file, folder).await? {
                payload.remove_but(&others).await?;
            }
        }
        let mut recorded = Recorded {
            folder,
            others,
            folders: BTreeSet::new(),
        };
        for path in &plan.usenet_outputs {
            recorded.remove(path).await?;
        }
        if delete_extracted {
            for path in &plan.unpack_outputs {
                recorded.remove(path).await?;
            }
            for unpacked_into in &plan.unpack_folders {
                recorded.note_folder(Path::new(unpacked_into));
            }
        }
        let kept_folders = recorded.remove_folders().await;
        if !kept_folders.is_empty() {
            tracing::info!(package_id = %package.id, folders = ?kept_folders, "folders of an unpack stay: they hold files that are not recorded as unpacked");
        }
        rd_core::failpoint!("scheduler.before_package_reset_rows", || anyhow::anyhow!(
            "crash point: the package's data is gone and its rows are not reset yet"
        ));
        let reset = self
            .database
            .reset_package(package.id, delete_extracted)
            .await?;
        if !package.destination.is_empty() && folder != self.config.downloads_directory {
            remove_empty_package_directory(&package.destination, package.nzb_import_id).await;
        }
        Ok(PackageReset {
            files: reset.len(),
            kept_folders,
        })
    }
}

/// The refusals of a package reset, asked before anything is deleted.
fn refuse(package: &DownloadPackage, files: &[DownloadFile]) -> Result<()> {
    if files.iter().any(|file| file.state.holds_the_file()) {
        bail!(StoreError::wrong_state(REFUSAL));
    }
    let failed = package.state == PackageState::Failed
        || files
            .iter()
            .any(|file| matches!(file.state, DownloadState::Failed | DownloadState::Blocked));
    if !failed {
        bail!(PackageNotFailed);
    }
    if files
        .iter()
        .any(|file| file.kind == rd_core::DownloadKind::Usenet && file.nzb_file_id.is_none())
    {
        bail!(NzbDropped);
    }
    Ok(())
}

/// Whether `path` lies below `folder`: absolute, no `..`, and not the folder itself.
fn inside(folder: &Path, path: &Path) -> bool {
    path.is_absolute()
        && path != folder
        && path.starts_with(folder)
        && !path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
}

/// What the record of a package names, on its way out (RD-1650-04): the files go one by one, the
/// folders after them and only when they are empty.
struct Recorded<'a> {
    folder: &'a Path,
    /// What other packages have: a file of that place is theirs by now.
    others: ClaimedFiles,
    folders: BTreeSet<PathBuf>,
}

impl Recorded<'_> {
    /// Notes a folder for [`Self::remove_folders`].
    fn note_folder(&mut self, path: &Path) {
        if inside(self.folder, path) {
            // Without the separator a recorded folder ends in.
            self.folders.insert(path.components().collect());
        }
    }

    /// Removes the recorded file, or notes the folder. Anything that does not lie below the
    /// package folder is left alone, whatever the record says.
    async fn remove(&mut self, recorded: &str) -> Result<()> {
        let path = Path::new(recorded);
        if !inside(self.folder, path) {
            tracing::warn!(path = %path.display(), "a recorded entry outside the package folder was left alone");
            return Ok(());
        }
        if recorded.ends_with('/') {
            self.note_folder(path);
            return Ok(());
        }
        match tokio::fs::symlink_metadata(path).await {
            Ok(metadata) if metadata.is_dir() => {
                self.note_folder(path);
                Ok(())
            }
            Ok(_) if is_anothers(&self.others, path).await => Ok(()),
            Ok(_) if resolves_inside(self.folder, path).await => remove_file_if_present(path).await,
            Ok(_) => Ok(()),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Removes the noted folders, the deepest first, and answers those that hold something still,
    /// by their path below the package folder. A folder in one that stays is not named.
    async fn remove_folders(self) -> Vec<String> {
        // Backwards, every folder comes after what is in it.
        for path in self.folders.iter().rev() {
            if resolves_inside(self.folder, path).await {
                crate::finish::remove_if_empty(path).await;
            }
        }
        let mut kept: Vec<&PathBuf> = Vec::new();
        for path in &self.folders {
            if !kept.iter().any(|around| path.starts_with(around))
                && tokio::fs::symlink_metadata(path)
                    .await
                    .is_ok_and(|metadata| metadata.is_dir())
            {
                kept.push(path);
            }
        }
        kept.into_iter()
            .filter_map(|path| path.strip_prefix(self.folder).ok())
            .map(|path| path.to_string_lossy().into_owned())
            .collect()
    }
}

#[cfg(test)]
#[path = "control_reset_package_shared_tests.rs"]
mod shared_tests;
#[cfg(test)]
#[path = "control_reset_package_tests.rs"]
mod tests;
