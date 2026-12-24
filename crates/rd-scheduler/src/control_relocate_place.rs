//! Putting what a package move carries into the folder it goes to (RD-1640-06).
//!
//! The folder is shared with every download and move that ends there, and one of them at a time
//! has its turn (`crate::places`). A copy to another drive can take an hour, so it is made
//! without the turn, under a name of its own beside the target, and the turn is taken for the
//! two short steps only: the rename within one drive, and the one that gives the finished copy
//! its name. Whether that name is free is asked in the same turn it is taken in, never before
//! the copy: what took it meanwhile keeps it, and the copy goes beside it.
//!
//! | Stopped | Original | In the target folder | The next pass |
//! | --- | --- | --- | --- |
//! | during the copy | there | a part of it under the temporary name | removes that, copies again |
//! | after the copy (`scheduler.before_move_copy_placed`) | there | all of it under that name | the same |
//! | after the copy has its name (`scheduler.before_move_source_removed`) | there | the copy | compares, removes the original |
//!
//! The last row holds for the unpacked rest as well (RD-1660-10, `earlier_copy`).

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use anyhow::Result;
use rd_core::{DownloadId, PackageId};
use rd_files::{PlacedCopy, VerifiedMoveError};

use crate::{SchedulerHandle, promised::Own};

/// The name a copy of the file or package `id` has in `folder` until it is whole and proven.
/// One name per file: two moves of one file name into one folder do not meet under it, and a
/// pass finds what the one before it left.
fn aside_in(folder: &Path, id: impl std::fmt::Display) -> PathBuf {
    folder.join(format!(".{id}.rdmove"))
}

/// Removes what a stopped pass left of the copies of `id` in the folders of its move.
pub(super) async fn discard_asides(origins: &[PathBuf], to: &Path, id: impl std::fmt::Display) {
    for folder in origins {
        rd_files::discard_aside(&aside_in(folder, &id)).await;
    }
    rd_files::discard_aside(&aside_in(to, &id)).await;
}

impl SchedulerHandle {
    /// Puts the file or folder `from` into `to` under `name`, or under the next free name when
    /// that one is taken. The original stays where a copy was needed; the caller removes it.
    pub(super) async fn put_into(
        &self,
        from: &Path,
        to: &Path,
        name: &str,
        own: Own,
    ) -> Result<(PathBuf, PlacedCopy)> {
        match self.rename_to_free(from, to, name, own).await? {
            Some(renamed) => Ok(renamed),
            None => self.copy_to_free(from, to, name, own).await,
        }
    }

    /// The half of [`Self::put_into`] within one drive; `None` between two.
    async fn rename_to_free(
        &self,
        from: &Path,
        to: &Path,
        name: &str,
        own: Own,
    ) -> Result<Option<(PathBuf, PlacedCopy)>> {
        let _turn = self.folder_turn(to).await;
        let target = self.free_name(to, name, own).await?;
        let placed = rd_files::rename_into(from, &target).await?;
        Ok(placed.map(|placed| (target, placed)))
    }

    /// The half of [`Self::put_into`] between two drives.
    async fn copy_to_free(
        &self,
        from: &Path,
        to: &Path,
        name: &str,
        own: Own,
    ) -> Result<(PathBuf, PlacedCopy)> {
        let aside = match own {
            Own::File(id) => aside_in(to, id),
            Own::Package(id) => aside_in(to, id),
        };
        let placed = rd_files::copy_aside(from, &aside).await?;
        // The copy is whole and has no name yet that anybody looks for.
        rd_core::failpoint!("scheduler.before_move_copy_placed", || anyhow::anyhow!(
            "crash point: scheduler.before_move_copy_placed"
        ));
        let named = async {
            let _turn = self.folder_turn(to).await;
            let target = self.free_name(to, name, own).await?;
            rd_files::put_in_place(&aside, &target).await?;
            anyhow::Ok(target)
        }
        .await;
        match named {
            Ok(target) => Ok((target, placed)),
            Err(error) => {
                rd_files::discard_aside(&aside).await;
                Err(error)
            }
        }
    }

    /// Removes the original of what was copied to `to`, unless the drive of `to` went meanwhile:
    /// then the copy lies on the disk below its mount point, where nobody finds it once the
    /// drive is back.
    pub(super) async fn release_original(
        &self,
        from: &Path,
        to: &Path,
        placed: &PlacedCopy,
    ) -> Result<()> {
        if placed.source_remains
            && let Some(drive) = self.missing_drive(to).await
        {
            anyhow::bail!("the drive mounted at {} went away", drive.display());
        }
        Ok(rd_files::release_source(from, placed).await?)
    }

    /// `name` in `folder`, or the next one neither on the disk nor promised to anybody. The
    /// caller has the turn at the folder.
    async fn free_name(&self, folder: &Path, name: &str, own: Own) -> Result<PathBuf> {
        let promised = self.promised_names(folder, own).await?;
        let wanted = folder.join(name);
        // The name itself and not what a link under it leads to.
        let free = match tokio::fs::symlink_metadata(&wanted).await {
            Ok(_) => false,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            // A folder that cannot be asked is not written into.
            Err(error) => return Err(error.into()),
        };
        Ok(if free && !promised.holds(name) {
            wanted
        } else {
            promised.free_path(folder, name)
        })
    }

    /// Moves whatever is still sitting in the former package directory into the new one; `false`
    /// when something has to be tried again.
    ///
    /// Staging directories are skipped because `relocate_file` already carried their checkpoints
    /// over. What can never be copied to another drive, a link that leads nowhere for one, is
    /// logged and stays, which leaves the old directory standing rather than losing it. So does the
    /// folder that `to` lies in, and a link that leads to it (RD-1660-02): it cannot go into itself,
    /// and without the link the path of `to` would lead nowhere.
    ///
    /// An entry the path of another package leads through stays as well (RD-1660-11). None of these
    /// has to be tried again: the move ends without them, and the old folder stays with what is in it.
    ///
    /// `resumed` when an earlier pass was on its way to `to`: only then a copy can lie there whose
    /// original was not removed any more.
    pub(super) async fn carry_over_remaining(
        &self,
        package_id: PackageId,
        from: &Path,
        to: &Path,
        resumed: bool,
    ) -> bool {
        // The listing is taken in full before anything moves: moving entries out of a directory
        // that is still being iterated makes the reader skip the ones behind them.
        let leftovers = match leftovers_of(from).await {
            Ok(leftovers) => leftovers,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
            Err(error) => {
                tracing::warn!(path = %from.display(), %error, "the former folder was not read");
                return false;
            }
        };
        if leftovers.is_empty() {
            return true;
        }
        if let Err(error) = tokio::fs::create_dir_all(to).await {
            tracing::warn!(path = %to.display(), %error, "the new folder was not created");
            return false;
        }
        let needed = match self.needed_by_paths(package_id, &leftovers, to).await {
            Ok(needed) => needed,
            Err(error) => {
                tracing::warn!(path = %from.display(), %error, "whose way leads through the former folder is not known");
                return false;
            }
        };
        let mut complete = true;
        let own = Own::Package(package_id);
        let mut used = HashSet::new();
        for (name, path) in leftovers {
            let moved = async {
                if rd_files::holds_folder(&path, to).await? {
                    tracing::info!(path = %path.display(), "the new folder lies in it; it stays");
                    return anyhow::Ok(());
                }
                if needed.contains(&path) {
                    tracing::info!(path = %path.display(), "the path of a package leads through it; it stays");
                    return Ok(());
                }
                let mut found = self.rename_to_free(&path, to, &name, own).await?;
                if found.is_none() && resumed {
                    found = self.earlier_copy(package_id, &path, to, &name, &used).await;
                }
                let (target, placed) = match found {
                    Some(found) => found,
                    None => self.copy_to_free(&path, to, &name, own).await?,
                };
                used.insert(target);
                // As for a file of the queue: the copy has its name, the original is there.
                rd_core::failpoint!("scheduler.before_move_source_removed", || {
                    anyhow::anyhow!("crash point: scheduler.before_move_source_removed")
                });
                self.release_original(&path, to, &placed).await
            }
            .await;
            if let Err(error) = moved {
                complete &= error
                    .downcast_ref::<VerifiedMoveError>()
                    .is_some_and(VerifiedMoveError::is_lasting);
                tracing::warn!(
                    path = %path.display(),
                    %error,
                    "leftover was not carried over to the new category directory"
                );
            }
        }
        complete
    }

    /// Those of `leftovers` that the path of another package leads through, or that of `to`.
    async fn needed_by_paths(
        &self,
        package_id: PackageId,
        leftovers: &[(String, PathBuf)],
        to: &Path,
    ) -> Result<Vec<PathBuf>> {
        let mut folders = self.database.folders_of_others(package_id).await?;
        folders.push(to.to_path_buf());
        let entries = leftovers.iter().map(|(_, path)| path.clone()).collect();
        Ok(rd_files::entries_on_the_way(entries, folders).await?)
    }

    /// Whether `path` is the payload another download's row names, by whichever path; with no
    /// `this`, any row's.
    pub(super) async fn owned_by_another(
        &self,
        path: &Path,
        this: Option<DownloadId>,
    ) -> Result<bool> {
        let destinations = self
            .database
            .list_packages()
            .await?
            .into_iter()
            .map(|package| (package.id, PathBuf::from(package.destination)))
            .collect::<std::collections::HashMap<_, _>>();
        let rows = self.database.list_downloads().await?;
        let payloads = rows
            .iter()
            .filter(|other| Some(other.id) != this && !other.file_name.is_empty())
            .filter_map(|other| {
                destinations
                    .get(&other.package_id)
                    .map(|destination| destination.join(&other.file_name))
            });
        Ok(rd_files::ClaimedFiles::new(payloads).hold(path).await?)
    }
}

/// What lies in `folder` besides the staging directories, with the names a row could hold.
async fn leftovers_of(folder: &Path) -> std::io::Result<Vec<(String, PathBuf)>> {
    let mut leftovers = Vec::new();
    let mut entries = tokio::fs::read_dir(folder).await?;
    while let Some(entry) = entries.next_entry().await? {
        if let Some(name) = entry.file_name().to_str()
            && !name.starts_with(".rdownloader")
        {
            leftovers.push((name.to_owned(), entry.path()));
        }
    }
    Ok(leftovers)
}
