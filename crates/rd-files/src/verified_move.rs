//! A move that proves its copy before it lets go of the original (RD-150-02).
//!
//! [`crate::move_file`] falls back to copy-and-remove across devices and trusts the copy the
//! moment `copy` returns. That is the first half of a verified move. This is the second: the
//! copy goes to a temporary name beside the target, both sides are hashed, and only a copy
//! whose SHA-256 equals the original's is renamed into place — atomically, inside the target
//! directory — before the original is removed.
//!
//! The protocol is split in two steps on purpose, [`place_verified`] and [`release_source`],
//! so that the instant between them is one a caller can name as a crash point. Every state a
//! stop can leave behind is one the next attempt recognises:
//!
//! | Stopped | Found by the next attempt | It does |
//! | --- | --- | --- |
//! | during the copy | original, a temporary file | drops the temporary file, copies again |
//! | after the rename into place | original and an identical target | verifies, removes the original |
//! | after the removal | the target alone | nothing is left to do |
//!
//! A caller that shares the target folder with others takes the same steps one by one, so that it
//! can hold the folder for the short ones and not for the copy (RD-1640-06): [`rename_into`], and
//! where that answers that the two are on different drives, [`copy_aside`] and [`put_in_place`].
//!
//! No step ever removes the last copy: the original goes only after the target was verified
//! to hold the same bytes, and a failed or mismatching copy removes the temporary file and
//! nothing else. Of a folder only the files go that were copied and have not changed since
//! ([`crate::originals`]). A file is no copy of itself: where the target name is the original by
//! another path it is there already, and where it is a link to the original it is a taken name
//! ([`crate::same_place`], RD-1640-10).

use std::{
    io::{ErrorKind, Read as _, Write as _},
    path::{Path, PathBuf},
};

use rd_core::ChecksumAlgorithm;
use sha2::{Digest as _, Sha256};

use crate::{
    compute_checksum,
    originals::{Originals, Stamp},
};

/// The buffer the cross-device copy reads through (RD-1560-25).
const COPY_BUFFER_BYTES: usize = 1024 * 1024;

/// Why a verified move did not happen, or not whole. What was not copied is untouched in every
/// case.
#[derive(Debug, thiserror::Error)]
pub enum VerifiedMoveError {
    /// The target name holds a different file; the caller picks another name.
    #[error("{} already holds a different file", .0.display())]
    TargetTaken(PathBuf),
    /// The copy did not hash to the original's digest and was discarded.
    #[error("the copy of {} did not verify against the original", .0.display())]
    Mismatch(PathBuf),
    /// It is not what was copied, or was not there to be copied: somebody worked on it during the
    /// move.
    #[error("{} was added or changed during the move and stays where it is", .0.display())]
    Changed(PathBuf),
    #[error("move {} to {}: {source}", from.display(), to.display())]
    Io {
        from: PathBuf,
        to: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("hash {}: {reason}", path.display())]
    Hash {
        path: PathBuf,
        reason: anyhow::Error,
    },
}

impl VerifiedMoveError {
    /// A stable code for the history and the interface.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::TargetTaken(_) => "storage.move_target_taken",
            Self::Mismatch(_) => "storage.move_verification_failed",
            Self::Changed(_) => "storage.move_original_changed",
            Self::Io { .. } | Self::Hash { .. } => "storage.move_failed",
        }
    }

    /// Whether the next attempt ends the same way, whatever the drives do: what was to be moved
    /// cannot be copied, a link that leads nowhere for one.
    #[must_use]
    pub fn is_lasting(&self) -> bool {
        matches!(self, Self::Io { source, .. }
            if matches!(source.kind(), ErrorKind::Unsupported | ErrorKind::IsADirectory))
    }
}

/// Where the content is after [`place_verified`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacedCopy {
    pub size_bytes: u64,
    /// SHA-256 both sides were verified to share; `None` when a rename within one device moved
    /// the file itself and there was nothing to compare.
    pub digest: Option<String>,
    /// Whether the original is still there and [`release_source`] has to remove it.
    pub source_remains: bool,
    /// What [`release_source`] removes, and nothing besides.
    pub(crate) originals: Originals,
}

/// Puts the content of `from` at `to`, verified. The caller creates the target directory.
///
/// Within one device this is a rename. Across devices it copies to a temporary name, compares
/// the SHA-256 of both sides and renames the copy into place; the original stays until
/// [`release_source`]. A target that already holds the identical file — what a stop after the
/// rename leaves behind — is accepted as placed. So is one that is `from` itself by another path,
/// with nothing left to remove; a link to `from` is a taken name.
pub async fn place_verified(from: &Path, to: &Path) -> Result<PlacedCopy, VerifiedMoveError> {
    let io = |source: std::io::Error| VerifiedMoveError::Io {
        from: from.to_path_buf(),
        to: to.to_path_buf(),
        source,
    };
    let source_size = tokio::fs::metadata(from).await.map_err(io)?.len();
    if tokio::fs::metadata(to).await.is_ok() {
        if crate::same_place::is_name_of(to, from).await.map_err(io)? {
            return Ok(PlacedCopy {
                size_bytes: source_size,
                digest: None,
                source_remains: false,
                originals: Originals::default(),
            });
        }
        // The resume of a stopped move, or somebody else's file: only the bytes can tell.
        return identical_copy(from, to)
            .await?
            .ok_or_else(|| VerifiedMoveError::TargetTaken(to.to_path_buf()));
    }
    match tokio::fs::rename(from, to).await {
        Ok(()) => Ok(PlacedCopy {
            size_bytes: source_size,
            digest: None,
            source_remains: false,
            originals: Originals::default(),
        }),
        Err(error) if crate::moves::is_cross_device(&error) => copy_verified(from, to).await,
        Err(error) => Err(io(error)),
    }
}

/// The file at `to` as the copy of `from` that a stop left before the original went; `None` when
/// nothing is there, or something else, or `from` itself by another path or a link.
pub async fn identical_copy(
    from: &Path,
    to: &Path,
) -> Result<Option<PlacedCopy>, VerifiedMoveError> {
    let before = tokio::fs::metadata(from)
        .await
        .map_err(|source| failed(from, to, source))?;
    let size_bytes = before.len();
    let Ok(existing) = tokio::fs::metadata(to).await else {
        return Ok(None);
    };
    if !existing.is_file() || existing.len() != size_bytes {
        return Ok(None);
    }
    if crate::leads_to(to, from)
        .await
        .map_err(|source| failed(from, to, source))?
    {
        return Ok(None);
    }
    let original = sha256(from).await?;
    // Reading both takes long, and the name may lead to another file by now.
    if sha256(to).await? != original || crate::ensure_in_place(to, &existing).await.is_err() {
        return Ok(None);
    }
    Ok(Some(PlacedCopy {
        size_bytes,
        digest: Some(original),
        source_remains: true,
        originals: Originals::file(from, Stamp::of(&before)).copied_to(to),
    }))
}

/// Moves the file or folder `from` to the free name `to` where a rename can do that; `None`, and
/// nothing changed, when the two are on different drives. A rename replaces what is at `to`, so
/// the caller holds the folder and has made sure that the name is free.
pub async fn rename_into(from: &Path, to: &Path) -> Result<Option<PlacedCopy>, VerifiedMoveError> {
    let size_bytes = tokio::fs::symlink_metadata(from)
        .await
        .map_err(|source| failed(from, to, source))?
        .len();
    match tokio::fs::rename(from, to).await {
        Ok(()) => Ok(Some(PlacedCopy {
            size_bytes,
            digest: None,
            source_remains: false,
            originals: Originals::default(),
        })),
        Err(error) if crate::moves::is_cross_device(&error) => Ok(None),
        Err(source) => Err(failed(from, to, source)),
    }
}

pub(crate) fn failed(from: &Path, to: &Path, source: std::io::Error) -> VerifiedMoveError {
    VerifiedMoveError::Io {
        from: from.to_path_buf(),
        to: to.to_path_buf(),
        source,
    }
}

/// Removes the original of a placed copy, as far as it is still what was copied. Nothing to do
/// when the rename already moved it, nor when the name the copy is known by leads to the original:
/// then that is the only one.
///
/// # Errors
///
/// [`VerifiedMoveError::Changed`] when something was added or changed since and stays; the rest
/// is gone then.
pub async fn release_source(from: &Path, placed: &PlacedCopy) -> Result<(), VerifiedMoveError> {
    if !placed.source_remains {
        return Ok(());
    }
    let originals = placed.originals.clone();
    tokio::task::spawn_blocking(move || originals.remove())
        .await
        .map_err(|error| failed(from, from, std::io::Error::other(error)))?
}

/// Both steps at once, for a caller that has no crash point to put between them.
pub async fn verified_move_file(from: &Path, to: &Path) -> Result<PlacedCopy, VerifiedMoveError> {
    let placed = place_verified(from, to).await?;
    release_source(from, &placed).await?;
    Ok(placed)
}

/// The temporary name a copy is written under, beside its target.
///
/// Public for a caller that takes a stopped move back and must leave nothing behind
/// (RD-1100-10): a stop during the copy leaves this name, and only this name, beside the target.
#[must_use]
pub fn move_temporary_of(to: &Path) -> PathBuf {
    let name = to
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    to.with_file_name(format!(".{name}.rdmove"))
}

/// The cross-device half: copy, sync, hash both sides, rename into place. The original stays.
///
/// Two reads of the bytes, not three (RD-1560-25): the original is hashed while it is copied,
/// and the copy is read back once, after its sync, to be hashed against it.
///
/// Also a copy in its own right, for a caller that has to keep the original — the full backup
/// hands one archive to several destinations (RD-160-02). The rename replaces what is at `to`,
/// so the caller makes sure the name is free.
pub async fn copy_verified(from: &Path, to: &Path) -> Result<PlacedCopy, VerifiedMoveError> {
    let temporary = move_temporary_of(to);
    let mut placed = copy_aside(from, &temporary).await?;
    let result = put_in_place(&temporary, to).await;
    if result.is_err() {
        discard_aside(&temporary).await;
    }
    placed.originals = placed.originals.copied_to(to);
    result.map(|()| placed)
}

/// Copies the file or folder `from` to `aside`, a name nobody else uses beside its target, and
/// proves the copy against the original. The original stays, and `aside` is empty again when this
/// fails; what an earlier, stopped copy left there is not trusted and goes first.
///
/// A file that changes while it is read is not copied. In a folder the others are, and that one
/// is left to [`release_source`], which says so.
pub async fn copy_aside(from: &Path, aside: &Path) -> Result<PlacedCopy, VerifiedMoveError> {
    let io = |source: std::io::Error| failed(from, aside, source);
    let original = tokio::fs::symlink_metadata(from).await.map_err(io)?;
    discard_aside(aside).await;
    let result = async {
        if original.is_dir() {
            let (size_bytes, originals) = copy_folder(from, aside).await?;
            return Ok(PlacedCopy {
                size_bytes,
                digest: None,
                source_remains: true,
                originals,
            });
        }
        if original.is_symlink() && tokio::fs::metadata(from).await.is_err() {
            return Err(io(std::io::Error::from(ErrorKind::Unsupported)));
        }
        let copied = copy_into_new(from, aside).await.map_err(io)?;
        if copied.copy_digest != copied.original_digest {
            return Err(VerifiedMoveError::Mismatch(from.to_path_buf()));
        }
        if copied.changed {
            return Err(VerifiedMoveError::Changed(from.to_path_buf()));
        }
        Ok(PlacedCopy {
            size_bytes: copied.size_bytes,
            digest: Some(copied.original_digest),
            source_remains: true,
            originals: Originals::file(from, copied.stamp),
        })
    }
    .await;
    if result.is_err() {
        discard_aside(aside).await;
    }
    result
}

/// Gives the proven copy at `aside` its name, in one step and durably: only then may the original
/// go. As with [`rename_into`] the caller has made sure that the name is free.
pub async fn put_in_place(aside: &Path, to: &Path) -> Result<(), VerifiedMoveError> {
    tokio::fs::rename(aside, to)
        .await
        .map_err(|source| failed(aside, to, source))?;
    if let Some(folder) = to.parent().map(Path::to_path_buf) {
        let _ = tokio::task::spawn_blocking(move || crate::durable::sync_directory(&folder)).await;
    }
    Ok(())
}

/// Copies the folder `from` with everything in it to `to`, which is not there yet, each file
/// synced and proven like a single one. Answers the bytes of its files, and what they are.
async fn copy_folder(from: &Path, to: &Path) -> Result<(u64, Originals), VerifiedMoveError> {
    let (source, target) = (from.to_path_buf(), to.to_path_buf());
    tokio::task::spawn_blocking(move || copy_folder_blocking(&source, &target))
        .await
        .map_err(|error| failed(from, to, std::io::Error::other(error)))?
}

fn copy_folder_blocking(from: &Path, to: &Path) -> Result<(u64, Originals), VerifiedMoveError> {
    // Its own target below it, by whichever path: the copy would never end (RD-1660-02).
    let refused = |error| failed(from, to, error);
    if crate::same_place::holds(from, crate::same_place::folder_of(to)).map_err(refused)? {
        return Err(refused(ErrorKind::Unsupported.into()));
    }
    let mut pending = vec![(from.to_path_buf(), to.to_path_buf())];
    let mut size_bytes = 0;
    let mut originals = Originals::default();
    let mut changed = None;
    while let Some((source, target)) = pending.pop() {
        let io = |error: std::io::Error| failed(&source, &target, error);
        std::fs::create_dir(&target).map_err(io)?;
        originals.add_folder(&source);
        for entry in std::fs::read_dir(&source).map_err(io)? {
            let entry = entry.map_err(io)?;
            let (child, copy) = (entry.path(), target.join(entry.file_name()));
            let kind = entry.file_type().map_err(io)?;
            if kind.is_dir() {
                pending.push((child, copy));
                continue;
            }
            // A link is followed to a file, as for a single one; a folder behind it, or nothing,
            // is not this folder's content.
            let file = match std::fs::metadata(&child) {
                Ok(metadata) => metadata.is_file(),
                Err(_) if kind.is_symlink() => false,
                Err(error) => return Err(failed(&child, &copy, error)),
            };
            if !file {
                return Err(failed(&child, &copy, ErrorKind::Unsupported.into()));
            }
            let copied =
                copy_and_hash(&child, &copy).map_err(|error| failed(&child, &copy, error))?;
            if copied.copy_digest != copied.original_digest {
                return Err(VerifiedMoveError::Mismatch(child));
            }
            if copied.changed {
                std::fs::remove_file(&copy).map_err(io)?;
                changed = Some(child);
                continue;
            }
            size_bytes += copied.size_bytes;
            originals.add_file(&child, copied.stamp);
        }
        crate::durable::sync_directory(&target);
    }
    match changed {
        // Nothing to carry yet: another empty folder with every attempt helps nobody.
        Some(path) if !originals.has_files() => Err(VerifiedMoveError::Changed(path)),
        _ => Ok((size_bytes, originals)),
    }
}

/// What [`copy_into_new`] wrote, and the SHA-256 of both sides.
#[derive(Debug)]
struct Copied {
    size_bytes: u64,
    original_digest: String,
    copy_digest: String,
    /// The original before it was read, and whether it was another one afterwards.
    stamp: Stamp,
    changed: bool,
}

/// Copies `from` into a file created at `to`, which must not exist: `create_new` neither
/// follows nor replaces a link somebody put under the predictable name after it was cleared
/// (RD-1190-19) — `tokio::fs::copy` would have written through it. The copy keeps the
/// original's permissions and is synced before it is read back and hashed.
///
/// One blocking task with one buffer: the original is hashed as it is read for the copy, so
/// the whole move reads the bytes twice - once from the original, once from the copy.
async fn copy_into_new(from: &Path, to: &Path) -> std::io::Result<Copied> {
    let (from, to) = (from.to_path_buf(), to.to_path_buf());
    tokio::task::spawn_blocking(move || copy_and_hash(&from, &to))
        .await
        .map_err(std::io::Error::other)?
}

fn copy_and_hash(from: &Path, to: &Path) -> std::io::Result<Copied> {
    let mut buffer = vec![0_u8; COPY_BUFFER_BYTES];
    let mut source = std::fs::File::open(from)?;
    let before = source.metadata()?;
    let (stamp, permissions) = (Stamp::of(&before), before.permissions());
    // Opened for writing: Windows flushes a file only through a handle with write access and
    // answers a read-only one with "Access is denied".
    let mut target = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    let mut hasher = Sha256::new();
    let mut size_bytes = 0_u64;
    loop {
        let read = read_chunk(&mut source, &mut buffer, from)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        target.write_all(&buffer[..read])?;
        size_bytes += read as u64;
    }
    let changed = Stamp::of(&source.metadata()?) != stamp;
    target.sync_all()?;
    target.set_permissions(permissions)?;
    drop(target);
    let original_digest = hex::encode(hasher.finalize());

    let mut copy = std::fs::File::open(to)?;
    let mut hasher = Sha256::new();
    loop {
        let read = read_chunk(&mut copy, &mut buffer, to)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(Copied {
        size_bytes,
        original_digest,
        copy_digest: hex::encode(hasher.finalize()),
        stamp,
        changed,
    })
}

/// One read into `buffer`, retried when a signal interrupted it; counted per path in tests.
fn read_chunk(file: &mut std::fs::File, buffer: &mut [u8], path: &Path) -> std::io::Result<usize> {
    let read = loop {
        match file.read(buffer) {
            Ok(read) => break read,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    };
    #[cfg(test)]
    tests::count_read(path, read);
    #[cfg(not(test))]
    let _ = path;
    Ok(read)
}

/// Removes what a stopped copy left under a temporary name; nothing there is no error.
pub async fn discard_aside(path: &Path) {
    let removed = match tokio::fs::symlink_metadata(path).await {
        Ok(left) if left.is_dir() => tokio::fs::remove_dir_all(path).await,
        Ok(_) => tokio::fs::remove_file(path).await,
        Err(error) => Err(error),
    };
    if let Err(error) = removed
        && !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
    {
        tracing::warn!(path = %path.display(), %error, "a temporary move copy was left behind");
    }
}

async fn sha256(path: &Path) -> Result<String, VerifiedMoveError> {
    compute_checksum(path, ChecksumAlgorithm::Sha256)
        .await
        .map(|computed| computed.value)
        .map_err(|reason| VerifiedMoveError::Hash {
            path: path.to_path_buf(),
            reason,
        })
}

#[cfg(test)]
#[path = "verified_move_tests.rs"]
mod tests;
