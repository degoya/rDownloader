//! The user's own scripts and the archive password list, copied into a backup (RD-1650-19).
//!
//! Neither may keep a backup from being written: what cannot be taken along is left out and named
//! in the manifest ([`LeftOut`]), which the run's row and a restore's preview show. The scripts
//! folder goes in as a whole or not at all once it is past what a backup holds; half a folder would
//! look like all of it. A link is not followed, as it could point anywhere.
//!
//! The password list is a secret. The archive is sealed and there is no unsealed one, so the list
//! lies where the database and the credentials lie: in the private staging folder until the archive
//! is written, and in the sealed archive.

use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use crate::manifest::{
    LeftOut, MAX_PASSWORD_LIST_BYTES, MAX_SCRIPT_BYTES, MAX_SCRIPTS, PASSWORD_LIST_LEFT_OUT,
    PASSWORD_LIST_PART, PartKind, SCRIPTS_FOLDER_LEFT_OUT, SCRIPTS_LEFT_OUT, SCRIPTS_PREFIX,
    is_safe_member_name,
};

/// Where the two lie, by the settings; `None` takes none. A path with nothing there is no part.
#[derive(Clone, Debug, Default)]
pub struct UserFiles {
    pub scripts: Option<PathBuf>,
    pub password_list: Option<PathBuf>,
}

/// What a run staged of them, and what it could not.
#[derive(Debug, Default)]
pub(crate) struct Collected {
    pub(crate) parts: Vec<(String, PartKind)>,
    pub(crate) left_out: Vec<LeftOut>,
}

impl Collected {
    fn leave_out(&mut self, code: &str, count: u64, path: &Path, reason: &str) {
        tracing::warn!(code, count, path = %path.display(), reason, "left out of the backup");
        self.left_out.push(LeftOut {
            code: code.to_owned(),
            count,
        });
    }
}

/// Copies what `from` names into `staging`, under the names the archive gives it.
///
/// # Errors
///
/// When the staging cannot be written; a source that cannot be read is left out.
pub(crate) fn collect(from: &UserFiles, staging: &Path) -> anyhow::Result<Collected> {
    let mut collected = Collected::default();
    if let Some(scripts) = &from.scripts {
        collect_scripts(scripts, staging, &mut collected)?;
    }
    if let Some(list) = &from.password_list {
        match copy_file(
            list,
            &staging.join(PASSWORD_LIST_PART),
            MAX_PASSWORD_LIST_BYTES,
        )? {
            Copied::Whole(_) => collected
                .parts
                .push((PASSWORD_LIST_PART.to_owned(), PartKind::PasswordList)),
            Copied::Missing => {}
            Copied::Refused(reason) => {
                collected.leave_out(PASSWORD_LIST_LEFT_OUT, 1, list, &reason);
            }
        }
    }
    Ok(collected)
}

/// The files below a scripts folder: their paths below it, `/`-separated.
#[derive(Default)]
struct Listing {
    files: Vec<String>,
    /// Links, devices, names an archive cannot carry, folders that cannot be read.
    skipped: u64,
}

fn collect_scripts(folder: &Path, staging: &Path, collected: &mut Collected) -> anyhow::Result<()> {
    // The staging lies in the data directory. A scripts folder around it would put the database and
    // the vault into the backup a second time, and the backup into itself.
    if let (Ok(scripts), Ok(own)) = (folder.canonicalize(), staging.canonicalize())
        && own.starts_with(&scripts)
    {
        collected.leave_out(
            SCRIPTS_FOLDER_LEFT_OUT,
            1,
            folder,
            "the folder contains the data directory",
        );
        return Ok(());
    }
    let listing = match list(folder) {
        Ok(Some(listing)) => listing,
        Ok(None) => {
            collected.leave_out(SCRIPTS_FOLDER_LEFT_OUT, 1, folder, "too many files");
            return Ok(());
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            collected.leave_out(SCRIPTS_FOLDER_LEFT_OUT, 1, folder, &error.to_string());
            return Ok(());
        }
    };
    let target = staging.join(SCRIPTS_PREFIX);
    let mut skipped = listing.skipped;
    let mut room = MAX_SCRIPT_BYTES;
    let mut parts = Vec::with_capacity(listing.files.len());
    for below in listing.files {
        match copy_file(&folder.join(&below), &target.join(&below), room)? {
            Copied::Whole(size) => {
                room -= size;
                parts.push((format!("{SCRIPTS_PREFIX}/{below}"), PartKind::Script));
            }
            Copied::Missing => {}
            Copied::Refused(reason) if reason == TOO_LARGE => {
                rd_files::durable::remove_any(&target)?;
                collected.leave_out(SCRIPTS_FOLDER_LEFT_OUT, 1, folder, TOO_LARGE);
                return Ok(());
            }
            Copied::Refused(reason) => {
                tracing::warn!(script = %below, %reason, "a script cannot be backed up");
                skipped += 1;
            }
        }
    }
    collected.parts.extend(parts);
    if skipped > 0 {
        collected.leave_out(
            SCRIPTS_LEFT_OUT,
            skipped,
            folder,
            "links, unreadable files or names an archive cannot carry",
        );
    }
    Ok(())
}

/// Every plain file below `folder`, sorted; `None` when there are more than a backup holds.
fn list(folder: &Path) -> io::Result<Option<Listing>> {
    let mut found = Listing::default();
    let mut seen = 0_usize;
    let mut pending = vec![(folder.to_path_buf(), String::new())];
    while let Some((directory, relative)) = pending.pop() {
        let entries = match std::fs::read_dir(&directory) {
            Ok(entries) => entries,
            // Only the folder itself says whether there are scripts at all.
            Err(error) if relative.is_empty() => return Err(error),
            Err(error) => {
                tracing::warn!(%error, path = %directory.display(), "a folder of scripts cannot be read");
                found.skipped += 1;
                continue;
            }
        };
        for entry in entries {
            let entry = entry?;
            seen += 1;
            if seen > MAX_SCRIPTS {
                return Ok(None);
            }
            let kind = entry.file_type()?;
            let Some(below) = entry.file_name().to_str().map(|name| {
                if relative.is_empty() {
                    name.to_owned()
                } else {
                    format!("{relative}/{name}")
                }
            }) else {
                found.skipped += 1;
                continue;
            };
            if !is_safe_member_name(&format!("{SCRIPTS_PREFIX}/{below}")) {
                found.skipped += 1;
            } else if kind.is_dir() {
                pending.push((entry.path(), below));
            } else if kind.is_file() {
                found.files.push(below);
            } else {
                found.skipped += 1;
            }
        }
    }
    found.files.sort();
    Ok(Some(found))
}

const TOO_LARGE: &str = "larger than a backup holds";

pub(crate) enum Copied {
    Whole(u64),
    Missing,
    Refused(String),
}

/// Copies one plain file of at most `limit` bytes with its executable bit. What is wrong with the
/// source is [`Copied::Refused`]; only the target's own trouble is an error.
pub(crate) fn copy_file(from: &Path, to: &Path, limit: u64) -> anyhow::Result<Copied> {
    // Asked before it is opened: opening a pipe waits for whoever writes into it.
    let metadata = match std::fs::metadata(from) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Copied::Missing),
        Err(error) => return Ok(Copied::Refused(error.to_string())),
    };
    if !metadata.is_file() {
        return Ok(Copied::Refused("no plain file".to_owned()));
    }
    let source = match File::open(from) {
        Ok(source) => source,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Copied::Missing),
        Err(error) => return Ok(Copied::Refused(error.to_string())),
    };
    if metadata.len() > limit {
        return Ok(Copied::Refused(TOO_LARGE.to_owned()));
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut target = File::create_new(to)?;
    // One byte more than allowed shows a file that grew since it was measured.
    let copied = io::copy(&mut source.take(limit.saturating_add(1)), &mut target)?;
    if copied > limit {
        drop(target);
        std::fs::remove_file(to)?;
        return Ok(Copied::Refused(TOO_LARGE.to_owned()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let executable = metadata.permissions().mode() & 0o111 != 0;
        let mode = if executable { 0o700 } else { 0o600 };
        target.set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    Ok(Copied::Whole(copied))
}
