//! The file side of a torrent move: placing, comparing and clearing the torrent's files.

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use rd_core::{DownloadId, TorrentJobState};
use rd_files::{PlacedCopy, VerifiedMoveError};

use super::Relocation;
use crate::{TorrentError, TorrentErrorKind};

/// What was placed, by the file's path in the torrent.
pub(super) type Placed = HashMap<PathBuf, PlacedCopy>;

/// Puts every file of the torrent that is on disk at the new place, originals kept where a
/// copy was needed.
///
/// Fails when a drive went meanwhile (RD-1640-06): the rest of the files would be missing, or lie
/// on the disk below the mount point, while the originals are removed.
pub(super) async fn place_all(relocation: &Relocation) -> Result<Placed> {
    let drives = drives_of(relocation).await?;
    let mut placed = Placed::new();
    for relative in &relocation.files {
        let source = relocation.source_folder().join(relative);
        // Deselected files and padding were never written.
        if !exists(&source).await? {
            continue;
        }
        let target = relocation.target_folder().join(relative);
        create_parent(&target).await?;
        let copy = rd_files::place_verified(&source, &target)
            .await
            .with_context(|| format!("move {}", relative.display()))?;
        placed.insert(relative.clone(), copy);
    }
    anyhow::ensure!(
        drives_of(relocation).await? == drives,
        "a drive of the move went away"
    );
    Ok(placed)
}

/// The mount points the two folders of the move lie on, where that can be told.
async fn drives_of(relocation: &Relocation) -> Result<[Option<PathBuf>; 2]> {
    let folders = [
        relocation.source_folder().to_path_buf(),
        relocation.target_folder().to_path_buf(),
    ];
    Ok(tokio::task::spawn_blocking(move || {
        folders.map(|folder| rd_files::mounted(&folder).map(|drive| drive.mount_point))
    })
    .await?)
}

/// Removes the original at `source`, as far as it is what lies at `target`. `placed` is the copy
/// this process made; without it the two are compared, and a file that was never placed is placed
/// now. What was changed since, or put there by somebody else, stays (RD-1640-06).
pub(super) async fn release(
    source: &Path,
    target: &Path,
    placed: Option<&PlacedCopy>,
) -> Result<()> {
    let copy = match placed {
        Some(copy) => copy.clone(),
        None => {
            create_parent(target).await?;
            match rd_files::place_verified(source, target).await {
                Err(VerifiedMoveError::TargetTaken(_)) => {
                    tracing::warn!(path = %source.display(), "a file that is not the moved one was left in the former folder of a torrent");
                    return Ok(());
                }
                copy => copy?,
            }
        }
    };
    let released = rd_files::release_source(source, &copy).await;
    match released {
        Err(error @ VerifiedMoveError::Changed(_)) => {
            tracing::warn!(%error, "a file was left in the former folder of a torrent");
            Ok(())
        }
        other => other.map_err(Into::into),
    }
}

/// The torrent's files relative to its package folder, refused whole if one would leave it.
pub(super) fn torrent_files(state: &TorrentJobState) -> Result<Vec<PathBuf>> {
    let metadata = state
        .metadata
        .as_ref()
        .context("the torrent's file list is not known yet")?;
    metadata
        .files
        .iter()
        .map(|file| {
            rd_files::relative_path(&file.path).with_context(|| {
                format!("unsafe file path in the torrent: {}", file.display_path())
            })
        })
        .collect()
}

/// Removes the folders the torrent's files lived in, deepest first, and `root` itself — each
/// only when it is empty, so nothing that is not the torrent's goes with them.
pub(super) async fn remove_empty_folders(root: &Path, files: &[PathBuf]) {
    let folders: BTreeSet<&Path> = files
        .iter()
        .flat_map(|file| file.ancestors().skip(1))
        .filter(|folder| !folder.as_os_str().is_empty())
        .collect();
    let mut folders: Vec<&Path> = folders.into_iter().collect();
    folders.sort_by_key(|folder| std::cmp::Reverse(folder.components().count()));
    for folder in folders {
        let _ = tokio::fs::remove_dir(root.join(folder)).await;
    }
    let _ = tokio::fs::remove_dir(root).await;
}

/// Whether `path` is no folder yet or an empty one.
pub(super) async fn folder_is_free(path: &Path) -> bool {
    match tokio::fs::read_dir(path).await {
        Ok(mut entries) => matches!(entries.next_entry().await, Ok(None)),
        Err(error) => absent(&error),
    }
}

/// Refuses a move whose folders [`are_nested`]. The new folder is made for the question, because
/// one that is not there leads nowhere; what was made goes again with the refusal.
pub(super) async fn ensure_apart(from: &Path, to: &Path, files: &[PathBuf]) -> Result<()> {
    let mut made = Vec::new();
    for folder in to.ancestors() {
        if folder.as_os_str().is_empty() || exists(folder).await? {
            break;
        }
        made.push(folder);
    }
    // One that cannot be made is where the move fails by itself, and says why.
    let _ = tokio::fs::create_dir_all(to).await;
    let nested = are_nested(from, to, files).await;
    if matches!(nested, Ok(false)) {
        return Ok(());
    }
    for folder in made {
        let _ = tokio::fs::remove_dir(folder).await;
    }
    nested?;
    Err(TorrentError::new(
        TorrentErrorKind::SamePlace,
        "the new folder is the torrent's own, or one of the two lies inside the other",
    )
    .into())
}

/// Whether a file of the torrent can have one of its names in `from` and another in `to`
/// (RD-1660-02): the two are one folder, one is inside the other, or `to` is one of the torrent's
/// folders in `from`, by a link or a drive that is mounted twice. A file just placed would then
/// pass for the original of another one.
pub(super) async fn are_nested(from: &Path, to: &Path, files: &[PathBuf]) -> Result<bool> {
    if rd_files::folders_overlap(from, to)
        .await
        .context("compare the folders of the move")?
    {
        return Ok(true);
    }
    let folders: BTreeSet<PathBuf> = files
        .iter()
        .flat_map(|file| file.ancestors().skip(1))
        .map(|folder| from.join(folder))
        .collect();
    let to = to.to_path_buf();
    tokio::task::spawn_blocking(move || shows_in_one_of(&to, &folders))
        .await?
        .context("compare the folders of the move")
}

/// Whether an empty file made in `folder` shows in one of `others`: no path and no number tells
/// that of a part of a share that is mounted a second time.
fn shows_in_one_of(folder: &Path, others: &BTreeSet<PathBuf>) -> std::io::Result<bool> {
    let name = format!(".rdownloader-same-folder-{}", DownloadId::new());
    let probe = folder.join(&name);
    match std::fs::File::create_new(&probe) {
        Ok(_) => {}
        Err(error) if absent(&error) => return Ok(false),
        Err(error) => return Err(error),
    }
    let mut seen = Ok(false);
    for other in others {
        seen = match std::fs::symlink_metadata(other.join(&name)) {
            Ok(_) => Ok(true),
            Err(error) if absent(&error) => continue,
            Err(error) => Err(error),
        };
        break;
    }
    if let Err(error) = std::fs::remove_file(&probe) {
        tracing::warn!(path = %probe.display(), %error, "an empty probe file was left behind");
    }
    seen
}

/// Whether a file is there. A path below something that is not a folder holds nothing either.
pub(super) async fn exists(path: &Path) -> Result<bool> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(_) => Ok(true),
        Err(error) if absent(&error) => Ok(false),
        Err(error) => Err(error).with_context(|| format!("look for {}", path.display())),
    }
}

/// The answers that mean "nothing under that name".
fn absent(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

pub(super) async fn create_parent(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .with_context(|| format!("create {}", parent.display()))?;
    }
    Ok(())
}

/// Removes one file; one that is not there is fine.
pub(super) async fn discard(path: &Path) -> Result<()> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(error) if absent(&error) => Ok(()),
        Err(error) => Err(error).with_context(|| format!("remove {}", path.display())),
    }
}
