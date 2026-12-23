//! A folder of its own for a Usenet set (RD-1630-04).
//!
//! The volumes of an archive and the files a PAR2 set speaks of are found by their names, so a
//! volume filed as `name (1)` beside a stranger's file is lost to its set, and a repair would
//! take the stranger's file for the damaged one. When one name of a set is taken and the rule
//! puts files beside each other, the set as a whole goes beside instead: the package gets the
//! folder `<folder> (1)`, and every file of the set keeps its name in it.
//!
//! A stop at any point costs nothing. What is there already is linked (or copied) into the new
//! folder first, then the row names the new folder, and only then do the old names go: before
//! the switch the package is whole in the old folder, after it in the new one.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use rd_core::{DownloadFile, NzbFileId, PackageId, PackageState};
use rd_files::resolved_folder;

use crate::{SchedulerHandle, control::staging_directory, queue_reads::QueueRead};

/// A file of the set that is in the old folder.
struct Assembled {
    id: NzbFileId,
    path: PathBuf,
    target: PathBuf,
}

impl Assembled {
    /// Its name in the old folder, as a row could have it.
    fn name(&self) -> Option<&str> {
        self.path.file_name().and_then(|name| name.to_str())
    }

    fn is_among(&self, names: &HashSet<String>) -> bool {
        self.name().is_some_and(|name| names.contains(name))
    }
}

/// The folder a set leaves, the names it has there, and which other destinations are that
/// folder too: each is told once, however many files and questions there are.
struct Neighbours<'a> {
    folder: &'a Path,
    package_id: PackageId,
    names: Vec<String>,
    shared: HashMap<String, bool>,
}

impl SchedulerHandle {
    /// Gives the package of `file` a folder of its own beside `from`, where a stranger has one
    /// of its names, and takes everything of the set there but the files that are being fetched:
    /// they follow by [`Self::set_folder`]. The caller holds the turn at `from`.
    ///
    /// `None` when the package cannot have one: it has no folder of its own to begin with, or it
    /// is on its way to another one.
    pub(crate) async fn own_folder_for_set(
        &self,
        file: &DownloadFile,
        from: &Path,
    ) -> Result<Option<PathBuf>> {
        let Some(package) = self.database.get_package(file.package_id).await? else {
            return Ok(None);
        };
        let Some(import_id) = package.nzb_import_id else {
            return Ok(None);
        };
        let moving = self
            .database
            .package_previous_destination(package.id)
            .await?
            .is_some();
        if moving
            || package.state == PackageState::Postprocessing
            || resolved_folder(&self.config.downloads_directory).await == from
            || resolved_folder(Path::new(&package.destination)).await != from
        {
            return Ok(None);
        }
        let old_staging = staging_directory(from, Some(import_id));
        let Some(to) = self.free_folder_beside(from).await? else {
            return Ok(None);
        };
        let mut assembled = Vec::new();
        for (id, path) in self.database.nzb_output_paths(import_id).await? {
            let path = PathBuf::from(path);
            let Some(target) = path.file_name().map(|name| to.join(name)) else {
                continue;
            };
            // A path on record beside a `.part` was only meant to be taken.
            if path.parent() == Some(from)
                && is_file(&path).await
                && !is_file(&old_staging.join(format!("{id}.part"))).await
            {
                assembled.push(Assembled { id, path, target });
            }
        }
        let mut neighbours = Neighbours {
            folder: from,
            package_id: package.id,
            names: assembled
                .iter()
                .filter_map(|one| one.name().map(str::to_owned))
                .collect(),
            shared: HashMap::new(),
        };
        let switched = async {
            let taken = self.named_elsewhere(&mut neighbours).await?;
            for one in &assembled {
                self.bring(one, one.is_among(&taken)).await?;
            }
            let destination = to.to_str().context("the new folder is not UTF-8")?;
            self.database
                .switch_package_destination(
                    package.id,
                    package.destination.clone(),
                    destination.to_owned(),
                )
                .await
        }
        .await;
        if !matches!(switched, Ok(true)) {
            // Links and copies only; the set is where it was.
            if let Err(error) = tokio::fs::remove_dir_all(&to).await {
                tracing::warn!(path = %to.display(), %error, "an unused folder was not removed");
            }
            switched?;
            return Ok(None);
        }
        tracing::info!(
            package_id = %package.id,
            from = %from.display(),
            to = %to.display(),
            "a file of the set has a name that is taken; the set gets a folder of its own"
        );
        let rows = self.database.downloads_for_package(package.id).await?;
        // Asked again: another download may have taken up one of these files since. Without an
        // answer they all stay.
        let taken = match self.named_elsewhere(&mut neighbours).await {
            Ok(taken) => Some(taken),
            Err(error) => {
                tracing::warn!(package_id = %package.id, %error, "whether another package has a file of the set is not known; the old names stay");
                None
            }
        };
        for one in &assembled {
            let elsewhere = taken.as_ref().is_none_or(|taken| one.is_among(taken));
            let row = rows.iter().find(|row| row.nzb_file_id == Some(one.id));
            if let Err(error) = self.leave_old_name(one, row, elsewhere).await {
                tracing::warn!(path = %one.path.display(), %error, "a file of the set was not taken out of its old folder");
            }
        }
        for row in rows.iter().filter(|row| row.id != file.id) {
            // What is being fetched is brought by its own attempt.
            let (Some(_hold), Some(id)) = (self.hold_for_move(row.id).await, row.nzb_file_id)
            else {
                continue;
            };
            if let Err(error) = bring_part(from, &to, import_id, id).await {
                tracing::warn!(download_id = %row.id, %error, "a partial file did not follow its set");
            }
        }
        Ok(Some(to))
    }

    /// The folder of a file whose attempt began with `began`: another one only when the set has
    /// got a folder of its own meanwhile. A move that is on record is not waited for here; it
    /// takes the file along afterwards.
    pub async fn set_folder(&self, package_id: PackageId, began: &Path) -> Result<PathBuf> {
        let Some(package) = self.database.get_package(package_id).await? else {
            return Ok(began.to_path_buf());
        };
        let now = resolved_folder(Path::new(&package.destination)).await;
        let beside = now != began
            && now.parent() == began.parent()
            && self
                .database
                .package_previous_destination(package_id)
                .await?
                .is_none();
        Ok(if beside { now } else { began.to_path_buf() })
    }

    /// Takes the `.part` of an attempt that ended without its file to where the next one looks
    /// for it, when the set went to another folder while it ran.
    pub async fn part_follows_set(&self, file: &DownloadFile, began: &Path) -> Result<()> {
        let now = self.set_folder(file.package_id, began).await?;
        if now == began {
            return Ok(());
        }
        let package = self.database.get_package(file.package_id).await?;
        let import_id = package.and_then(|package| package.nzb_import_id);
        match (import_id, file.nzb_file_id) {
            (Some(import_id), Some(id)) => bring_part(began, &now, import_id, id).await,
            _ => Ok(()),
        }
    }

    /// Creates the first `<folder> (n)` that neither the disk nor another package has.
    async fn free_folder_beside(&self, folder: &Path) -> Result<Option<PathBuf>> {
        let (Some(parent), Some(name)) = (
            folder.parent(),
            folder.file_name().and_then(|name| name.to_str()),
        ) else {
            return Ok(None);
        };
        let destinations = self.package_destination_list().await?;
        for number in 1..=10_000_u32 {
            let candidate = parent.join(format!("{name} ({number})"));
            if destinations
                .iter()
                .any(|destination| Path::new(destination) == candidate)
            {
                continue;
            }
            match tokio::fs::create_dir(&candidate).await {
                Ok(()) => return Ok(Some(candidate)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("create the folder {}", candidate.display()));
                }
            }
        }
        Ok(None)
    }

    /// Puts `one` under its new name as well. A copy when another download has the file too
    /// (`elsewhere`), as after a `compare` that found it identical: two rows must not share what a
    /// repair writes to.
    async fn bring(&self, one: &Assembled, elsewhere: bool) -> Result<()> {
        if !elsewhere && tokio::fs::hard_link(&one.path, &one.target).await.is_ok() {
            return Ok(());
        }
        tokio::fs::copy(&one.path, &one.target)
            .await
            .with_context(|| format!("copy {} into the set's folder", one.path.display()))?;
        tokio::fs::File::options()
            .write(true)
            .open(&one.target)
            .await?
            .sync_all()
            .await
            .context("sync the copy")
    }

    /// `one` is in the new folder and the package names that one: the old name goes, unless it is
    /// another package's file as well (`elsewhere`).
    async fn leave_old_name(
        &self,
        one: &Assembled,
        row: Option<&DownloadFile>,
        elsewhere: bool,
    ) -> Result<()> {
        let target = one.target.to_string_lossy().into_owned();
        // The switch rewrote the path by the folder's name in the row, which may be a link.
        self.database
            .checkpoint_nzb_file_output(one.id, target.clone())
            .await?;
        if let Some(row) = row {
            self.database.move_indexed_content(row.id, target).await?;
            if elsewhere {
                return Ok(());
            }
        }
        tokio::fs::remove_file(&one.path).await?;
        Ok(())
    }

    /// The names in the folder of `neighbours` that a download of another package has as well.
    ///
    /// Asked for all of them together: only a package that has a file of such a name comes into
    /// question at all, so no other package's folder is looked at, whose drive may hang.
    async fn named_elsewhere(&self, neighbours: &mut Neighbours<'_>) -> Result<HashSet<String>> {
        if neighbours.names.is_empty() {
            return Ok(HashSet::new());
        }
        self.note_read(QueueRead::Neighbours);
        let files = self
            .database
            .files_named_elsewhere(&neighbours.names, neighbours.package_id)
            .await?;
        let mut taken = HashSet::new();
        for (destination, name) in files {
            let shared = match neighbours.shared.get(&destination) {
                Some(shared) => *shared,
                None => {
                    let shared = self.is_folder(&destination, neighbours.folder).await;
                    neighbours.shared.insert(destination, shared);
                    shared
                }
            };
            if shared {
                taken.insert(name);
            }
        }
        Ok(taken)
    }

    /// Whether `destination` leads to `folder`, which has its links resolved.
    async fn is_folder(&self, destination: &str, folder: &Path) -> bool {
        let destination = Path::new(destination);
        if destination == folder {
            return true;
        }
        self.note_read(QueueRead::NeighbourFolder);
        resolved_folder(destination).await == folder
    }
}

/// Moves the partial file of `id` from the staging directory below `from` to the one below `to`.
async fn bring_part(
    from: &Path,
    to: &Path,
    import_id: rd_core::NzbImportId,
    id: NzbFileId,
) -> Result<()> {
    let (old, new) = (
        staging_directory(from, Some(import_id)),
        staging_directory(to, Some(import_id)),
    );
    let name = format!("{id}.part");
    if is_file(&old.join(&name)).await {
        tokio::fs::create_dir_all(&new).await?;
        tokio::fs::rename(old.join(&name), new.join(&name)).await?;
    }
    crate::finish::remove_if_empty(&old).await;
    Ok(())
}

async fn is_file(path: &Path) -> bool {
    tokio::fs::metadata(path)
        .await
        .is_ok_and(|metadata| metadata.is_file())
}
