//! The drives the two folders of a torrent move lie on (RD-1670-03).
//!
//! An unmounted drive leaves its mount point behind, an empty folder: nothing seems to be there that
//! would have to be brought back or removed. The journal therefore names the drives the move began
//! with, and as long as one of them is missing the move is not settled:
//!
//! | Missing | The move | The torrent |
//! | --- | --- | --- |
//! | the drive of the folder the package names, or the one drive of both folders | waits | waits: its files are there |
//! | the other one | waits, with the copies on it | goes on: between two drives every file was copied |

use std::path::{Path, PathBuf};

use anyhow::Result;

use super::Relocation;

/// The mount points of the old and the new folder, where that can be told.
pub(super) type Drives = [Option<String>; 2];

pub(super) async fn drives_of(from: &Path, to: &Path) -> Result<Drives> {
    let folders = [from.to_path_buf(), to.to_path_buf()];
    Ok(tokio::task::spawn_blocking(move || {
        folders.map(|folder| drive_of(&folder).map(|drive| drive.to_string_lossy().into_owned()))
    })
    .await?)
}

fn drive_of(folder: &Path) -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(pretended) = pretend::drive_of(folder) {
        return Some(pretended);
    }
    #[cfg(windows)]
    {
        // The drive or the share the path begins with goes with its drive.
        folder
            .ancestors()
            .last()
            .filter(|root| root.exists())
            .map(Path::to_path_buf)
    }
    #[cfg(not(windows))]
    {
        rd_files::mounted(folder).map(|drive| drive.mount_point)
    }
}

impl Relocation {
    /// Whether the drives of the old and the new folder are the ones the move began with. A drive that
    /// could not be told then counts as there.
    async fn drives_there(&self) -> Result<[bool; 2]> {
        let now = drives_of(self.source_folder(), self.target_folder()).await?;
        Ok([0, 1].map(|side| self.drives[side].is_none() || now[side] == self.drives[side]))
    }

    /// Whether both drives are there. `false` when only the one is missing that the torrent does not
    /// need: the package names the new folder when `committed`, otherwise the old one.
    ///
    /// # Errors
    ///
    /// When the torrent's files may be on a drive that is missing.
    pub(super) async fn both_drives(&self, committed: bool) -> Result<bool> {
        let there = self.drives_there().await?;
        if there == [true, true] {
            return Ok(true);
        }
        let own = usize::from(committed);
        anyhow::ensure!(
            there[own] && self.drives[own].is_some() && self.drives[0] != self.drives[1],
            "a drive the torrent's files are on is not mounted"
        );
        Ok(false)
    }

    /// Fails when a drive went meanwhile: what was not found there may be there all the same.
    pub(super) async fn ensure_drives(&self) -> Result<()> {
        anyhow::ensure!(
            self.drives_there().await? == [true, true],
            "a drive of the move went away"
        );
        Ok(())
    }
}

/// Drives that are there or not because a test says so; a test cannot mount one.
#[cfg(test)]
pub(super) mod pretend {
    use std::{
        collections::BTreeMap,
        path::{Path, PathBuf},
        sync::{Mutex, MutexGuard, PoisonError},
    };

    /// By mount point; each test has its own folder.
    static DRIVES: Mutex<BTreeMap<PathBuf, bool>> = Mutex::new(BTreeMap::new());

    fn drives() -> MutexGuard<'static, BTreeMap<PathBuf, bool>> {
        DRIVES.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// From now on `mount_point` is one, with its drive there or not.
    #[cfg_attr(not(all(unix, feature = "failpoints")), allow(dead_code))]
    pub(in crate::relocate) fn mounted(mount_point: &Path, there: bool) {
        drives().insert(mount_point.to_path_buf(), there);
    }

    pub(super) fn drive_of(folder: &Path) -> Option<PathBuf> {
        drives()
            .iter()
            .find(|(mount_point, _)| folder.starts_with(mount_point))
            .map(|(mount_point, there)| {
                if *there {
                    mount_point.clone()
                } else {
                    PathBuf::from("/")
                }
            })
    }
}
