//! The payload of one queue row (RD-1540-05): what of its package folder is provably the row's
//! own. Deleting finished data ("delete files", a reset with its finished files, a package reset)
//! and carrying it to a new category folder go through here and nowhere else.
//!
//! Only a row that finished (`Completed`, `Seeding`) has a payload. Any other row's name may be
//! a stranger's: a row the collision rule skipped carries the name of the file that was already
//! there, and that file is somebody else's. Every entry lies below the package folder, whatever
//! the row or a torrent's metadata say: a name with a separator, `..` or a root in it is no entry.

use std::{
    ffi::OsStr,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use rd_core::{DownloadFile, DownloadKind, DownloadState, TorrentJobState};
use rd_files::{ClaimedFiles, plain_name, relative_path};

use super::removal::remove_file_if_present;
use crate::SchedulerHandle;

/// The entries of one row's payload, each below its package folder.
#[derive(Debug)]
pub(crate) struct Payload {
    folder: PathBuf,
    /// Relative to `folder`, made of plain names only.
    entries: Vec<PathBuf>,
    kind: DownloadKind,
}

impl SchedulerHandle {
    /// The payload of `file` in its package `folder`; `None` when it has none there. A torrent's
    /// is its file list, read from the row's torrent state.
    pub(crate) async fn payload(
        &self,
        file: &DownloadFile,
        folder: &Path,
    ) -> Result<Option<Payload>> {
        let torrent = if file.kind == DownloadKind::Torrent && finished(file.state) {
            self.database.download_torrent_state(file.id).await?
        } else {
            None
        };
        Ok(Payload::of(file, folder, torrent.as_ref()))
    }
}

impl Payload {
    /// The payload of `file` in `folder`, from the row alone and, for a torrent, its state.
    ///
    /// A torrent's payload is the files of its metadata the plan selected: a multi-file
    /// torrent's files lie in the package folder directly, and its name names nothing on disk
    /// (RD-1540-06). Without metadata a torrent has no payload anyone could name. A path of the
    /// metadata that would leave the folder is no entry.
    pub(crate) fn of(
        file: &DownloadFile,
        folder: &Path,
        torrent: Option<&TorrentJobState>,
    ) -> Option<Self> {
        if !finished(file.state) || folder.as_os_str().is_empty() {
            return None;
        }
        let entries = if file.kind == DownloadKind::Torrent {
            torrent_entries(file, torrent?)
        } else if plain_name(&file.file_name) {
            vec![PathBuf::from(&file.file_name)]
        } else {
            tracing::warn!(download_id = %file.id, "a finished file's name is no plain name; it is not its payload");
            Vec::new()
        };
        Some(Self {
            folder: folder.to_owned(),
            entries,
            kind: file.kind,
        })
    }

    /// The entries, relative to the package folder.
    #[cfg(test)]
    pub(crate) fn entries(&self) -> &[PathBuf] {
        &self.entries
    }

    /// The one entry under the row's own name, when that is the whole payload: what a category
    /// move carries over file by file. A multi-file torrent has none; its files follow with the
    /// rest of the folder.
    pub(crate) fn single(&self, file_name: &str) -> Option<&Path> {
        match self.entries.as_slice() {
            [only] if only.as_os_str() == OsStr::new(file_name) => Some(only),
            _ => None,
        }
    }

    /// Deletes the payload. Every entry is tried; the first failure is the answer. An entry
    /// whose folder resolves outside the package folder on disk (a symlinked subfolder) stays,
    /// and so does a folder under a file's name, unless the row is a gallery, whose folder the
    /// runner claimed for it alone. A torrent's subfolders go after its files, once empty.
    pub(crate) async fn remove(&self) -> Result<()> {
        self.remove_but(&ClaimedFiles::default()).await
    }

    /// [`Self::remove`], and what is among `others` stays: with the rule "compare" two packages
    /// can have one file.
    pub(crate) async fn remove_but(&self, others: &ClaimedFiles) -> Result<()> {
        let mut first_error = None;
        for entry in &self.entries {
            let path = self.folder.join(entry);
            if is_anothers(others, &path).await {
                continue;
            }
            if let Err(error) = self.remove_entry(&path).await
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
        if self.kind == DownloadKind::Torrent {
            remove_empty_subfolders(&self.folder, &self.entries).await;
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    async fn remove_entry(&self, path: &Path) -> Result<()> {
        if !resolves_inside(&self.folder, path).await {
            return Ok(());
        }
        match tokio::fs::symlink_metadata(path).await {
            Ok(metadata) if metadata.is_dir() => {
                if self.kind == DownloadKind::Gallery {
                    tokio::fs::remove_dir_all(path)
                        .await
                        .with_context(|| format!("remove {}", path.display()))?;
                } else {
                    tracing::warn!(path = %path.display(), "a folder under a finished file's name was left alone");
                }
                Ok(())
            }
            Ok(_) => remove_file_if_present(path)
                .await
                .with_context(|| format!("remove {}", path.display())),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error).with_context(|| format!("inspect {}", path.display())),
        }
    }
}

/// Whether the row finished, which is what gives it a payload at all.
fn finished(state: DownloadState) -> bool {
    matches!(state, DownloadState::Completed | DownloadState::Seeding)
}

/// The name a runner reported for a finished file, as the row stores it (RD-1540-05): itself
/// when it is one plain path component, else what [`rd_files::sanitize_file_name`] makes of it.
/// A torrent's name came straight from its metadata, and `../../.bashrc` made a file outside
/// the download folder the row's payload: deleting the package's files, a reset and the unpack
/// went there.
pub(crate) fn stored_name(name: &str) -> String {
    if plain_name(name) {
        name.to_owned()
    } else {
        rd_files::sanitize_file_name(name)
    }
}

/// The selected files of a torrent, each a plain relative path; none without metadata.
fn torrent_entries(file: &DownloadFile, state: &TorrentJobState) -> Vec<PathBuf> {
    let Some(metadata) = state.metadata.as_ref() else {
        return Vec::new();
    };
    rd_core::resolve_plan(metadata, &state.plan)
        .files
        .into_iter()
        .filter(|decision| decision.included)
        .filter_map(|decision| {
            let relative = relative_path(&decision.path);
            if relative.is_none() {
                tracing::warn!(
                    download_id = %file.id,
                    path = %decision.path.join("/"),
                    "a torrent file outside the package folder is not its payload"
                );
            }
            relative
        })
        .collect()
}

/// Whether `path` is another package's file (RD-1650-04); `true` as well when that cannot be told.
pub(super) async fn is_anothers(others: &ClaimedFiles, path: &Path) -> bool {
    match others.hold(path).await {
        Ok(false) => false,
        Ok(true) => {
            tracing::info!(path = %path.display(), "a file another package has as well stays");
            true
        }
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "whose file this is cannot be told; it stays");
            true
        }
    }
}

/// Whether the folder `path` lies in resolves below `folder` on disk too. A missing folder holds
/// nothing to delete or move, which is a `false` as well.
pub(super) async fn resolves_inside(folder: &Path, path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    let (Ok(folder), Ok(parent)) = (
        tokio::fs::canonicalize(folder).await,
        tokio::fs::canonicalize(parent).await,
    ) else {
        return false;
    };
    let inside = parent.starts_with(&folder);
    if !inside {
        tracing::warn!(path = %path.display(), "a payload whose folder resolves elsewhere was left alone");
    }
    inside
}

/// Removes the subfolders a torrent's files lived in, deepest first, each only when empty. The
/// package folder itself is the removal's to judge, not this.
async fn remove_empty_subfolders(folder: &Path, entries: &[PathBuf]) {
    let subfolders: std::collections::BTreeSet<&Path> = entries
        .iter()
        .flat_map(|entry| entry.ancestors().skip(1))
        .filter(|subfolder| !subfolder.as_os_str().is_empty())
        .collect();
    let mut subfolders: Vec<&Path> = subfolders.into_iter().collect();
    subfolders.sort_by_key(|subfolder| std::cmp::Reverse(subfolder.components().count()));
    for subfolder in subfolders {
        crate::finish::remove_if_empty(&folder.join(subfolder)).await;
    }
}

#[path = "control_payload_handed_over.rs"]
mod handed_over;

#[cfg(test)]
#[path = "control_payload_tests.rs"]
mod tests;
