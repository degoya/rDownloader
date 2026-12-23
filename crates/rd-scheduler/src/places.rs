//! Putting a finished file into its folder: whose turn it is, and the way in for the kinds the
//! built-in transfer does not cover (RD-1620-24).
//!
//! The collision rule itself is [`crate::collision`]'s. Here is what FTP, SFTP and object
//! storage need to pass through it like an HTTP download ([`SchedulerHandle::choose_place`]
//! before the first byte, `worker::finish_download` at the end), and what Usenet needs, which
//! learns a file's name from its articles and so asks once, at the end
//! ([`SchedulerHandle::place_late`]).

use std::{
    collections::HashMap,
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use anyhow::Result;
use rd_core::DownloadFile;
use rd_files::StorageRoot;
use tokio::sync::OwnedMutexGuard;

use crate::{
    SchedulerHandle,
    collision::{Decision, Rule, audit_overwrite, before_transfer, decide},
    finish::adopt_existing_final,
};

/// The folders finished files are being put into right now.
///
/// Asking whether a name is free and taking it are two steps. Two downloads of one name that
/// finish together would both find it free, and the second rename replaces the first file
/// whatever the rule says; so one file at a time per folder.
#[derive(Default)]
pub(crate) struct Places(Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>);

/// The turn at one folder, given back when it is dropped.
#[must_use]
pub struct FolderTurn {
    _held: OwnedMutexGuard<()>,
}

impl Places {
    async fn turn_at(&self, folder: &Path) -> FolderTurn {
        // One folder has one turn, by whichever link the caller got there.
        let folder = rd_files::resolved_folder(folder).await;
        let turn = {
            let mut folders = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            // A folder nobody holds or waits for is forgotten, so the map stays small.
            folders.retain(|_, turn| Arc::strong_count(turn) > 1);
            Arc::clone(folders.entry(folder).or_default())
        };
        FolderTurn {
            _held: turn.lock_owned().await,
        }
    }

    /// The turn at the folder `path` lies in.
    pub(crate) async fn turn_for(&self, path: &Path) -> FolderTurn {
        self.turn_at(path.parent().unwrap_or(path)).await
    }
}

/// Where a file a runner leaves in staging goes, chosen before its first byte.
pub(crate) struct Place {
    /// The row, under the plain name the file is stored under.
    pub(crate) file: DownloadFile,
    pub(crate) root: StorageRoot,
    pub(crate) staging: PathBuf,
    pub(crate) final_path: PathBuf,
}

/// Whether a file with a [`LateName`] belongs to a set that has to stay together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetFile {
    /// The name, if it is taken, is taken by something that is not of the set, and `alone` says
    /// that the set is this one file: only then can it take another name by itself.
    StrangersName { alone: bool },
    /// A file of the same set has the name already.
    OwnName,
}

/// A complete file in staging whose name is known only now.
pub struct LateName<'a> {
    pub file: &'a DownloadFile,
    pub part_path: &'a Path,
    /// Where it goes unless the rule says otherwise.
    pub path: PathBuf,
    pub set: SetFile,
}

/// What the collision rule made of a [`LateName`].
#[derive(Debug)]
pub enum LatePlace {
    /// The runner moves the file to `path` and then calls [`SchedulerHandle::placed`].
    Take {
        path: PathBuf,
        /// Whether that replaces a file, which is on the audit record already.
        replaces: bool,
    },
    /// The file at `path` has the same content and is this download; the part is not needed.
    Identical { path: PathBuf },
    /// The set keeps its names in another folder, this one: the runner asks again there, with
    /// that folder's turn.
    Elsewhere { folder: PathBuf },
    /// The row already says how the attempt ended: [`crate::RunOutcome::Settled`].
    Ended,
}

impl SchedulerHandle {
    /// What the built-in transfer does before its first byte, for a runner that leaves its
    /// file in staging: a finished file of its own that a stop left without its record is
    /// adopted, and the collision rule decides the name. `Break` when that ended the attempt.
    ///
    /// The part file is not looked at: the runner compares it with the row itself
    /// (`rd-transfer-file`), and there are no chunk rows to hold it against.
    pub(crate) async fn choose_place(
        &self,
        file: &DownloadFile,
        destination: &str,
    ) -> Result<ControlFlow<(), Place>> {
        let root = StorageRoot::download_destination(destination).await?;
        let staging = root.resolve(Path::new(".rdownloader"))?;
        let part_path = staging.join(format!("{}.part", file.id));
        let mut file = file.clone();
        let name = rd_files::sanitize_file_name(&file.file_name);
        if name != file.file_name {
            self.database
                .set_download_file_name(file.id, name.clone())
                .await?;
            file.file_name = name;
        }
        let total_bytes = file.total_bytes.map(rd_core::ByteCount::get);
        if adopt_existing_final(self, &file, root.path(), &staging, &part_path, total_bytes).await?
        {
            return Ok(ControlFlow::Break(()));
        }
        let ControlFlow::Continue(final_path) =
            before_transfer(self, &file, root.path(), &part_path, total_bytes).await?
        else {
            return Ok(ControlFlow::Break(()));
        };
        Ok(ControlFlow::Continue(Place {
            file,
            root,
            staging,
            final_path,
        }))
    }

    /// The turn at `folder`, to be held from [`Self::place_late`] until [`Self::placed`].
    pub async fn folder_turn(&self, folder: &Path) -> FolderTurn {
        self.places.turn_at(folder).await
    }

    /// Applies the collision rule to a complete file whose name is known only now. The caller
    /// holds the [`Self::folder_turn`] of its folder.
    pub async fn place_late(&self, late: LateName<'_>) -> Result<LatePlace> {
        let LateName {
            file,
            part_path,
            path,
            set,
        } = late;
        let rule = match set {
            SetFile::StrangersName { alone } => Rule::Set {
                own_name: false,
                alone,
            },
            SetFile::OwnName => Rule::Set {
                own_name: true,
                alone: false,
            },
        };
        match decide(self, file, part_path, path, None, rule).await? {
            Decision::Place(path, overwrite) => {
                if let Some(overwrite) = overwrite {
                    audit_overwrite(self, file, &path, overwrite).await?;
                }
                Ok(LatePlace::Take {
                    path,
                    replaces: overwrite.is_some(),
                })
            }
            Decision::Identical(path) => Ok(LatePlace::Identical { path }),
            Decision::Elsewhere(folder) => Ok(LatePlace::Elsewhere { folder }),
            Decision::Ended => Ok(LatePlace::Ended),
        }
    }

    /// The file of a [`LatePlace`] is where it belongs: its question is settled, and a file it
    /// replaced no longer lies there for the content index.
    pub async fn placed(&self, file: &DownloadFile, path: &Path, replaced: bool) -> Result<()> {
        if replaced {
            self.database
                .forget_indexed_path(path.to_string_lossy().into_owned(), file.id)
                .await?;
        }
        self.database.clear_collision_prompt(file.id).await
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, sync::Arc, time::Duration};

    use super::Places;

    #[tokio::test]
    async fn one_file_at_a_time_per_folder() {
        let places = Arc::new(Places::default());
        let first = places.turn_for(Path::new("/a/one.bin")).await;
        // Another folder does not wait.
        let other = places.turn_for(Path::new("/b/one.bin")).await;
        let waiting = {
            let places = Arc::clone(&places);
            tokio::spawn(async move { places.turn_for(Path::new("/a/two.bin")).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiting.is_finished(), "two turns at one folder");
        drop(first);
        let second = tokio::time::timeout(Duration::from_secs(10), waiting)
            .await
            .expect("the turn was passed on")
            .expect("task");
        drop((second, other));
        let _last = places.turn_for(Path::new("/c/one.bin")).await;
        assert_eq!(places.0.lock().expect("folders").len(), 1);
    }
}
