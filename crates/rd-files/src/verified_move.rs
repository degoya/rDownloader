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
//! No step ever removes the last copy: the original goes only after the target was verified
//! to hold the same bytes, and a failed or mismatching copy removes the temporary file and
//! nothing else.

use std::{
    io::{ErrorKind, Read as _, Write as _},
    path::{Path, PathBuf},
};

use rd_core::ChecksumAlgorithm;
use sha2::{Digest as _, Sha256};

use crate::compute_checksum;

/// The buffer the cross-device copy reads through (RD-1560-25).
const COPY_BUFFER_BYTES: usize = 1024 * 1024;

/// Why a verified move did not happen. The original is untouched in every case.
#[derive(Debug, thiserror::Error)]
pub enum VerifiedMoveError {
    /// The target name holds a different file; the caller picks another name.
    #[error("{} already holds a different file", .0.display())]
    TargetTaken(PathBuf),
    /// The copy did not hash to the original's digest and was discarded.
    #[error("the copy of {} did not verify against the original", .0.display())]
    Mismatch(PathBuf),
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
            Self::Io { .. } | Self::Hash { .. } => "storage.move_failed",
        }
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
}

/// Puts the content of `from` at `to`, verified. The caller creates the target directory.
///
/// Within one device this is a rename. Across devices it copies to a temporary name, compares
/// the SHA-256 of both sides and renames the copy into place; the original stays until
/// [`release_source`]. A target that already holds the identical file — what a stop after the
/// rename leaves behind — is accepted as placed.
pub async fn place_verified(from: &Path, to: &Path) -> Result<PlacedCopy, VerifiedMoveError> {
    let io = |source: std::io::Error| VerifiedMoveError::Io {
        from: from.to_path_buf(),
        to: to.to_path_buf(),
        source,
    };
    let source_size = tokio::fs::metadata(from).await.map_err(io)?.len();
    if let Ok(existing) = tokio::fs::metadata(to).await {
        // The resume of a stopped move, or somebody else's file: only the bytes can tell.
        if existing.is_file() && existing.len() == source_size {
            let original = sha256(from).await?;
            if sha256(to).await? == original {
                return Ok(PlacedCopy {
                    size_bytes: source_size,
                    digest: Some(original),
                    source_remains: true,
                });
            }
        }
        return Err(VerifiedMoveError::TargetTaken(to.to_path_buf()));
    }
    match tokio::fs::rename(from, to).await {
        Ok(()) => Ok(PlacedCopy {
            size_bytes: source_size,
            digest: None,
            source_remains: false,
        }),
        Err(error) if crate::moves::is_cross_device(&error) => copy_verified(from, to).await,
        Err(error) => Err(io(error)),
    }
}

/// Removes the original of a placed copy. Nothing to do when the rename already moved it.
pub async fn release_source(from: &Path, placed: &PlacedCopy) -> Result<(), VerifiedMoveError> {
    if !placed.source_remains {
        return Ok(());
    }
    match tokio::fs::remove_file(from).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(source) => Err(VerifiedMoveError::Io {
            from: from.to_path_buf(),
            to: from.to_path_buf(),
            source,
        }),
    }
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
    let io = |source: std::io::Error| VerifiedMoveError::Io {
        from: from.to_path_buf(),
        to: temporary.clone(),
        source,
    };
    // Whatever an earlier, stopped copy left under the temporary name is not trusted.
    discard(&temporary).await;
    let result = async {
        let copied = copy_into_new(from, &temporary).await.map_err(io)?;
        if copied.copy_digest != copied.original_digest {
            return Err(VerifiedMoveError::Mismatch(from.to_path_buf()));
        }
        let (size_bytes, original) = (copied.size_bytes, copied.original_digest);
        tokio::fs::rename(&temporary, to).await.map_err(io)?;
        Ok(PlacedCopy {
            size_bytes,
            digest: Some(original),
            source_remains: true,
        })
    }
    .await;
    if result.is_err() {
        discard(&temporary).await;
    }
    result
}

/// What [`copy_into_new`] wrote, and the SHA-256 of both sides.
#[derive(Debug)]
struct Copied {
    size_bytes: u64,
    original_digest: String,
    copy_digest: String,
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
    let permissions = source.metadata()?.permissions();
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

async fn discard(path: &Path) {
    if let Err(error) = tokio::fs::remove_file(path).await
        && error.kind() != ErrorKind::NotFound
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
