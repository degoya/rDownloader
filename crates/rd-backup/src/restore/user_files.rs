//! The user's own scripts and the archive password list at the switch of a restore (RD-1650-19).
//!
//! They differ from the database and the torrent folders in three ways:
//!
//! * **A backup may have none**: an older one, or one of an installation without them. Then the
//!   installation's own stay, so the marker names what the restore brings
//!   ([`PendingRestore::user_files`]); a roll-back would otherwise take the installation's for the
//!   restore's.
//! * **They are the person's work.** What the restore replaced is not removed once the restored
//!   installation started: [`keep`] moves it out of `restore-previous/` to a name of its own in the
//!   data directory, `scripts-before-restore-<time>`. It runs before anything removes that folder,
//!   at the end of a restore, at every start and before the next restore.
//! * **They may be mounted** by themselves, as a container does, and a mount cannot be renamed. A
//!   restore does not fail over that: the live one stays, and the restored one ends beside it as
//!   `scripts-from-backup-<time>`.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use rd_core::Timestamp;
use rd_files::durable::{exists, sync_directory};

use super::cutover::{Item, Items, Layout, PendingRestore, rename};
use crate::manifest::{PASSWORD_LIST_PART, SCRIPTS_PREFIX};

/// By the names a new installation gives them below the data directory; the archive uses the same.
pub const USER_FILES: [&str; 2] = [SCRIPTS_PREFIX, PASSWORD_LIST_PART];

/// Which of them a prepared restore brings.
pub(super) fn brought(prepared: &Path) -> Vec<String> {
    USER_FILES
        .iter()
        .filter(|name| exists(&prepared.join(name)))
        .map(|name| (*name).to_owned())
        .collect()
}

/// Puts a restored one in place of the live one. A live one that cannot be moved stays, and the
/// restored one waits in the staging for [`keep`].
pub(super) fn switch(item: &Item) -> Result<()> {
    if !exists(&item.staged) {
        return Ok(());
    }
    if exists(&item.live) {
        let moved = if exists(&item.aside) {
            Err(anyhow::anyhow!("an earlier one was set aside already"))
        } else {
            rename(&item.live, &item.aside)
        };
        if let Err(error) = moved {
            tracing::warn!(%error, path = %item.live.display(), "stays in place of the restored one");
            return Ok(());
        }
        rd_core::failpoint!("restore.after_live_set_aside", || anyhow::anyhow!(
            "crash point"
        ));
    }
    rename(&item.staged, &item.live)
}

/// Whether the live one is the restore's: it left the staging, and the installation's own was set
/// aside for it or, where there was none, the marker says that the restore brought one.
pub(super) fn is_restored(item: &Item, pending: Option<&PendingRestore>) -> bool {
    let brought = || {
        pending.is_some_and(|pending| {
            pending.user_files.iter().any(|name| {
                item.live
                    .file_name()
                    .is_some_and(|live| live == name.as_str())
            })
        })
    };
    exists(&item.live) && !exists(&item.staged) && (exists(&item.aside) || brought())
}

/// Moves the installation's earlier files out of `restore-previous/`, and restored ones a finished
/// switch had to leave out of the staging, to names of their own in the data directory. While the
/// staging holds the database it belongs to a restore that never happened, and nothing leaves it.
///
/// # Errors
///
/// When one cannot be moved; the caller must then leave the folder it lies in.
pub(super) fn keep(layout: &Layout) -> Result<()> {
    let Items { database, user, .. } = layout.items();
    let finished = !exists(&database.staged);
    for item in &user {
        if exists(&item.aside) {
            put_away(&item.aside, layout, item, "before-restore")?;
        }
        if finished && exists(&item.staged) {
            put_away(&item.staged, layout, item, "from-backup")?;
        }
    }
    Ok(())
}

fn put_away(from: &Path, layout: &Layout, item: &Item, why: &str) -> Result<()> {
    // Succeeds for an empty folder and nothing else.
    if fs::remove_dir(from).is_ok() {
        return Ok(());
    }
    let to = free_name(layout.data(), &item.live, why);
    rename(from, &to)?;
    sync_directory(layout.data());
    tracing::info!(path = %to.display(), "kept beside what a restore brought");
    Ok(())
}

/// `scripts-before-restore-20261224T120000Z`, and `.txt` where the live one has it; numbered when
/// the name is taken.
fn free_name(data: &Path, live: &Path, why: &str) -> PathBuf {
    let part = |part: Option<&std::ffi::OsStr>| {
        part.map(|part| part.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let stem = part(live.file_stem());
    let extension = match part(live.extension()) {
        extension if extension.is_empty() => extension,
        extension => format!(".{extension}"),
    };
    let stamp = Timestamp::now().strftime("%Y%m%dT%H%M%SZ").to_string();
    let mut number = 1_u32;
    loop {
        let again = if number == 1 {
            String::new()
        } else {
            format!("-{number}")
        };
        let path = data.join(format!("{stem}-{why}-{stamp}{again}{extension}"));
        if !exists(&path) {
            return path;
        }
        number += 1;
    }
}
