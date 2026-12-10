//! Fetching a manifest entry's bytes and turning them into a staged version directory.
//!
//! Three limits apply before anything is written anywhere the resolver can see it.
//!
//! * **The hash decides.** The bytes are hashed while they stream and compared against the
//!   manifest before the staging directory is promoted. A mismatch removes everything and
//!   reports [`ToolError::HashMismatch`]; there is no "install it anyway".
//! * **A size cap.** The manifest declares a size and the stream is cut off the moment it
//!   exceeds it. Without that, a mirror that answers with an endless body fills the disk of
//!   an installation that only asked for a 30 MB binary.
//! * **A timeout.** The whole transfer, not just the connect, so a stalled body cannot hold a
//!   request open forever.
//!
//! Unpacking adds two more. Every archive member is flattened to its base name, so no member
//! path can be written outside the staging directory, and the bytes an archive expands to are
//! counted against [`MAX_UNPACKED_BYTES`] as they are written rather than as the archive's own
//! headers claim them.
//!
//! The body goes to a file in the staging directory as it arrives and is unpacked from there
//! (RD-1560-25): an FFmpeg build held in memory whole was a hundred megabytes and more of
//! heap for the length of an install, up to the half gigabyte the cap allows.

use std::{
    io::{Read, Seek},
    path::Path,
};

use anyhow::Context;
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::{
    error::ToolError,
    manifest::{ArchiveFormat, ToolEntry},
};

/// Hard ceiling on one tool download, whatever the manifest declares.
///
/// A full ffmpeg build is around 100 MB; half a gigabyte is generous and still bounded.
pub(crate) const MAX_TOOL_BYTES: u64 = 512 * 1024 * 1024;

/// How long one tool download may take in total.
pub(crate) const DOWNLOAD_TIMEOUT_SECONDS: u64 = 900;

/// Largest amount this will unpack out of one archive, so a decompression bomb cannot expand
/// into the data directory.
///
/// A budget for the whole archive rather than a per-member cap: a thousand members just under
/// a per-member limit fill a disk exactly as well as one member over it, and an xz stream
/// says nothing trustworthy about how much it expands to until it has been expanded.
pub(crate) const MAX_UNPACKED_BYTES: u64 = MAX_TOOL_BYTES;

/// The name the download is kept under inside the staging directory until it is unpacked.
///
/// A leading dot: no archive member can land under it, since [`crate::store::validate_segment`]
/// refuses such a name, and it is removed before the directory is promoted.
pub const DOWNLOAD_FILE_NAME: &str = ".download";

/// Downloads `entry`, verifies its hash and lays the executables out in `staging`.
///
/// On any failure the caller discards the staging directory; nothing here promotes anything.
pub(crate) async fn fetch_into(
    client: &reqwest::Client,
    entry: &ToolEntry,
    staging: &Path,
) -> Result<(), ToolError> {
    let download = staging.join(DOWNLOAD_FILE_NAME);
    tokio::time::timeout(
        std::time::Duration::from_secs(DOWNLOAD_TIMEOUT_SECONDS),
        fetch_to_file(client, entry, &download),
    )
    .await
    .map_err(|_| ToolError::DownloadFailed {
        name: entry.name.clone(),
        reason: format!("no answer within {DOWNLOAD_TIMEOUT_SECONDS} seconds"),
    })??;
    unpack(entry, &download, staging).await?;
    // A raw tool was renamed out of it; an archive's file must not become part of the version.
    match tokio::fs::remove_file(&download).await {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(ToolError::Other(
            anyhow::Error::new(error).context(format!("remove {}", download.display())),
        )),
        _ => Ok(()),
    }
}

/// Streams the body into `destination`, hashing as it goes, and refuses it when the digest
/// does not match.
async fn fetch_to_file(
    client: &reqwest::Client,
    entry: &ToolEntry,
    destination: &Path,
) -> Result<(), ToolError> {
    let limit = entry.size.min(MAX_TOOL_BYTES);
    let response =
        client
            .get(&entry.url)
            .send()
            .await
            .map_err(|error| ToolError::DownloadFailed {
                name: entry.name.clone(),
                reason: rd_core::error_with_causes(&error),
            })?;
    if !response.status().is_success() {
        return Err(ToolError::DownloadFailed {
            name: entry.name.clone(),
            reason: format!("the server answered {}", response.status()),
        });
    }
    let write_error = |error: std::io::Error| {
        ToolError::Other(
            anyhow::Error::new(error).context(format!("write {}", destination.display())),
        )
    };
    let mut file = tokio::fs::File::create(destination)
        .await
        .map_err(write_error)?;
    let mut hasher = Sha256::new();
    let mut received = 0_u64;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| ToolError::DownloadFailed {
            name: entry.name.clone(),
            reason: rd_core::error_with_causes(&error),
        })?;
        if received + chunk.len() as u64 > limit {
            return Err(ToolError::DownloadFailed {
                name: entry.name.clone(),
                reason: format!("the body exceeds the declared {limit} bytes"),
            });
        }
        hasher.update(&chunk);
        file.write_all(&chunk).await.map_err(write_error)?;
        received += chunk.len() as u64;
    }
    // Every write handed to the file before it is read again, renamed or unpacked.
    file.flush().await.map_err(write_error)?;
    drop(file);
    if received != entry.size {
        return Err(ToolError::DownloadFailed {
            name: entry.name.clone(),
            reason: format!(
                "the body is {received} bytes, the manifest declares {}",
                entry.size
            ),
        });
    }
    let digest = hex::encode(hasher.finalize());
    if !digest.eq_ignore_ascii_case(&entry.sha256) {
        return Err(ToolError::HashMismatch {
            name: entry.name.clone(),
            version: entry.version.clone(),
        });
    }
    Ok(())
}

/// Lays the verified download at `payload` out in the staging directory: renamed to the tool's
/// name, or unpacked when the entry says it is an archive.
async fn unpack(entry: &ToolEntry, payload: &Path, staging: &Path) -> Result<(), ToolError> {
    match entry.archive {
        ArchiveFormat::Raw => {
            let destination = staging.join(executable_name(&entry.name));
            tokio::fs::rename(payload, &destination)
                .await
                .with_context(|| format!("write {}", destination.display()))
                .map_err(ToolError::Other)?;
            make_executable(&destination).await;
            Ok(())
        }
        ArchiveFormat::Zip | ArchiveFormat::TarXz => {
            let format = entry.archive;
            let target = staging.to_path_buf();
            let members = entry.members.clone();
            let name = entry.name.clone();
            let payload = payload.to_path_buf();
            let written = tokio::task::spawn_blocking(move || {
                let archive = std::io::BufReader::new(
                    std::fs::File::open(&payload).context("open the downloaded archive")?,
                );
                if format == ArchiveFormat::Zip {
                    extract_zip(archive, &members, &target)
                } else {
                    extract_tar_xz(archive, &members, &target)
                }
            })
            .await
            .map_err(|error| ToolError::Other(error.into()))?
            .map_err(|error| ToolError::DownloadFailed {
                name: name.clone(),
                reason: format!("{error:#}"),
            })?;
            if written.is_empty() {
                return Err(ToolError::DownloadFailed {
                    name,
                    reason: "the archive held none of the members the manifest named".to_owned(),
                });
            }
            for path in written {
                make_executable(&path).await;
            }
            // The resolver looks for `<version>/<executable_name>` and nothing else, so an
            // archive whose member carries another platform's name (`ffmpeg` where Windows
            // wants `ffmpeg.exe`) would activate a version that is never found. Each manifest
            // entry is one managed tool: ffmpeg and ffprobe are two entries naming their own
            // member, so the one program this entry must deliver is the one it is named after.
            let expected = executable_name(&entry.name);
            let delivered = tokio::fs::symlink_metadata(staging.join(&expected))
                .await
                .is_ok_and(|metadata| metadata.is_file());
            if !delivered {
                return Err(ToolError::DownloadFailed {
                    name,
                    reason: format!("the archive did not deliver {expected}"),
                });
            }
            Ok(())
        }
    }
}

/// Extracts the named members (or every regular file) of a ZIP into one flat directory.
fn extract_zip(
    payload: impl Read + Seek,
    members: &[String],
    staging: &Path,
) -> anyhow::Result<Vec<std::path::PathBuf>> {
    let mut archive = zip::ZipArchive::new(payload).context("read tool archive")?;
    let mut written = Vec::new();
    let mut budget = MAX_UNPACKED_BYTES;
    for index in 0..archive.len() {
        let mut file = archive.by_index(index)?;
        if !file.is_file() {
            continue;
        }
        let full_name = file.name()?.into_owned();
        let Some(base) = wanted_member(&full_name, members)? else {
            continue;
        };
        let destination = staging.join(base);
        write_member(&mut file, &destination, &full_name, &mut budget)?;
        written.push(destination);
    }
    Ok(written)
}

/// Extracts the named members (or every regular file) of an xz-compressed tar into one flat
/// directory.
///
/// Only regular files are taken. A tar can also carry symlinks, hard links, devices and
/// directories, and every one of them is a way to make an extraction write somewhere it was
/// not asked to; none of them is a way to deliver an executable, so none of them is followed.
fn extract_tar_xz(
    payload: impl Read,
    members: &[String],
    staging: &Path,
) -> anyhow::Result<Vec<std::path::PathBuf>> {
    // `false`: a single xz stream. Concatenated streams are legal xz and no tool release
    // uses them, so accepting them would only widen what a release host can append to a
    // build whose hash was published before the bytes were served.
    let reader = lzma_rust2::XzReader::new(payload, false);
    let mut archive = tar::Archive::new(reader);
    let mut written = Vec::new();
    let mut budget = MAX_UNPACKED_BYTES;
    for entry in archive.entries().context("read tool archive")? {
        let mut entry = entry.context("read tool archive member")?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let full_name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        let Some(base) = wanted_member(&full_name, members)? else {
            continue;
        };
        let destination = staging.join(base);
        write_member(&mut entry, &destination, &full_name, &mut budget)?;
        written.push(destination);
    }
    Ok(written)
}

/// The flat file name a wanted archive member lands under, or `None` when it was not asked
/// for.
///
/// Flattening to the base name is what makes a member path harmless: the resolver looks for
/// `<version>/<name>` and nothing else, so a nested archive layout must not survive into the
/// store — and a name with no separator left in it cannot climb out of the staging directory,
/// whatever the archive claims its entries are called. [`crate::store::validate_segment`]
/// then refuses what is left if it is still not usable as a file name.
fn wanted_member(full_name: &str, members: &[String]) -> anyhow::Result<Option<String>> {
    let Some(base) = full_name
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
    else {
        return Ok(None);
    };
    let wanted = members.is_empty()
        || members
            .iter()
            .any(|member| member == full_name || member == base);
    if !wanted {
        return Ok(None);
    }
    crate::store::validate_segment(base)
        .map_err(|_| anyhow::anyhow!("archive member {full_name} has an unusable name"))?;
    Ok(Some(base.to_owned()))
}

/// Writes one archive member out, spending at most `budget` bytes on it.
///
/// The budget counts bytes as they are written rather than trusting what the archive says a
/// member expands to: a header is a claim, and the whole point of the limit is the case where
/// that claim is a lie.
fn write_member(
    source: &mut impl Read,
    destination: &Path,
    full_name: &str,
    budget: &mut u64,
) -> anyhow::Result<()> {
    let mut sink = std::fs::File::create(destination)
        .with_context(|| format!("write {}", destination.display()))?;
    let allowed = *budget;
    let mut limited = source.take(allowed.saturating_add(1));
    let copied = std::io::copy(&mut limited, &mut sink)?;
    if copied > allowed {
        anyhow::bail!("archive member {full_name} exceeds the unpack limit");
    }
    *budget = allowed - copied;
    Ok(())
}

/// The file name a raw download lands under, `.exe` included where the platform wants one.
#[must_use]
pub fn executable_name(tool: &str) -> String {
    if cfg!(windows) {
        format!("{tool}.exe")
    } else {
        tool.to_owned()
    }
}

/// Marks a freshly written file executable on Unix. A no-op elsewhere, where the extension
/// decides.
async fn make_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).await;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

#[cfg(test)]
#[path = "download_tests.rs"]
mod tests;
