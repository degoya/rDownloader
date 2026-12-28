//! The installed plugins at the switch of a restore and at its roll-back (RD-1720-05).
//!
//! A backup that answers for the plugins replaces the ones here: after a restore on a fresh
//! installation there is exactly what the backup had, and what the first start installed by itself
//! is gone. The packages were checked before they were staged, and every start checks them again
//! before it loads one.
//!
//! The plugin folder is not moved as one, as the torrent folders are: it can be given its own place
//! (`--plugin-root`), a container can mount it, and neither a mount nor a folder on another file
//! system can be renamed into the data directory. So the folders in it, one per plugin, move one by
//! one, by rename or, across file systems, by a copy that is renamed into place once it is whole.
//!
//! `restore-previous-plugins/` in the data directory says how far that is:
//!
//! 1. The installation's plugins move into it. A plugin in both places is whole in there.
//! 2. [`SET_ASIDE`] is written into it: from here on, what lies in the plugin folder is the
//!    restore's.
//! 3. The staged plugins move into the plugin folder.
//!
//! A switch stopped anywhere goes on from there. A roll-back removes the restored plugins and then
//! the mark, if there is one, and only then brings the installation's own back: without the mark
//! nothing in the plugin folder is ever removed. The folder stays until the restore is finished.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rd_files::durable::{exists, remove_any, sync_directory, sync_file};

use super::cutover::{Layout, rename, write_atomically};
use crate::manifest::PLUGINS_PREFIX;

/// Below the data directory: the installation's plugins while a restore is not finished.
const PREVIOUS_PLUGINS_DIR: &str = "restore-previous-plugins";
/// In it: the installation's plugins are all in here.
const SET_ASIDE: &str = ".set-aside";
/// What a copy across file systems is called until it is whole. The installer's own prefix for
/// something half-done, so nothing ever takes it for a plugin.
const PARTIAL_PREFIX: &str = ".install-restore-";
/// What a file system puts at the top of a volume by itself.
const NOT_A_PLUGIN: &str = "lost+found";

fn aside(layout: &Layout) -> PathBuf {
    layout.data().join(PREVIOUS_PLUGINS_DIR)
}

/// Puts the staged plugins in place of the installed ones; nothing when the restore brings none.
/// Can run again after a stop.
pub(super) fn switch(layout: &Layout) -> Result<()> {
    let staged = layout.staged().join(PLUGINS_PREFIX);
    if !exists(&staged) {
        return Ok(());
    }
    let (live, aside) = (layout.plugins(), aside(layout));
    fs::create_dir_all(&aside)?;
    fs::create_dir_all(live).with_context(|| format!("create {}", live.display()))?;
    if !exists(&aside.join(SET_ASIDE)) {
        move_all(live, &aside)?;
        write_atomically(&aside.join(SET_ASIDE), b"")?;
    }
    rd_core::failpoint!("restore.after_plugins_set_aside", || anyhow::anyhow!(
        "crash point"
    ));
    move_all(&staged, live)
}

/// Brings the installation's plugins back, from any point of [`switch`] and of itself.
pub(super) fn roll_back(layout: &Layout) -> Result<()> {
    let (live, aside) = (layout.plugins(), aside(layout));
    if !exists(&aside) {
        return Ok(());
    }
    let mark = aside.join(SET_ASIDE);
    if exists(&mark) {
        for name in plugin_folders(live)? {
            remove_any(&live.join(name))?;
        }
        remove_any(&mark)?;
        sync_directory(&aside);
    }
    rd_core::failpoint!(
        "restore.after_restored_plugins_removed",
        || anyhow::anyhow!("crash point")
    );
    fs::create_dir_all(live).with_context(|| format!("create {}", live.display()))?;
    // Whatever is there twice was being taken away when the switch stopped: whole in here.
    move_all_over(&aside, live)?;
    remove_any(&aside)
}

/// Removes the replaced plugins once the restore is over.
pub(super) fn forget(layout: &Layout) -> Result<()> {
    remove_any(&aside(layout))
}

/// Moves every plugin folder of `from` into `to`. One that is in both was moved already, and only
/// its source was still there when an earlier pass stopped.
fn move_all(from: &Path, to: &Path) -> Result<()> {
    for name in plugin_folders(from)? {
        let (source, target) = (from.join(&name), to.join(&name));
        if exists(&target) {
            remove_any(&source)?;
        } else {
            move_folder(&source, &target)?;
        }
    }
    sync_directory(to);
    sync_directory(from);
    Ok(())
}

/// [`move_all`] where the source is the whole one of the two.
fn move_all_over(from: &Path, to: &Path) -> Result<()> {
    for name in plugin_folders(from)? {
        let (source, target) = (from.join(&name), to.join(&name));
        remove_any(&target)?;
        move_folder(&source, &target)?;
    }
    sync_directory(to);
    sync_directory(from);
    Ok(())
}

fn move_folder(from: &Path, to: &Path) -> Result<()> {
    match rename(from, to) {
        Ok(()) => return Ok(()),
        Err(error) => {
            tracing::debug!(%error, "a plugin folder is copied, not renamed");
        }
    }
    let mut partial = std::ffi::OsString::from(PARTIAL_PREFIX);
    partial.push(to.file_name().unwrap_or_default());
    let partial = to.with_file_name(partial);
    remove_any(&partial)?;
    copy_tree(from, &partial)
        .with_context(|| format!("copy {} to {}", from.display(), to.display()))?;
    rename(&partial, to)?;
    if let Some(parent) = to.parent() {
        sync_directory(parent);
    }
    remove_any(from)
}

/// Copies plain files and folders and writes them to the disk; a link is not followed.
fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)?;
            sync_file(&target)?;
        }
    }
    sync_directory(to);
    Ok(())
}

/// The folders of `root` that are plugins: not a plain file, nothing half-done.
fn plugin_folders(root: &Path) -> Result<Vec<std::ffi::OsString>> {
    let entries = match fs::read_dir(root) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.with_context(|| format!("read {}", root.display()))?,
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let half_done = name.to_string_lossy().starts_with(PARTIAL_PREFIX);
        if half_done {
            remove_any(&entry.path())?;
        } else if entry.file_type()?.is_dir() && name != NOT_A_PLUGIN {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}
