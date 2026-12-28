//! Putting the installation a restore replaced back (RD-160-03, RD-1640-12).
//!
//! A roll-back is as likely to be cut off as the switch it undoes, so it is one that can run
//! again from wherever it stopped. What makes that safe is one rule: **the staging says whose the
//! live files are.** While the restored database is in the staging, the live database and the
//! journals beside it are the installation's own; while it is not, they are the restored ones. A
//! torrent folder follows its own name in the staging in the same way; the scripts folder and the
//! password list do so only when the restore brought one (`user_files`). Hence the order:
//!
//! 1. The restored items go back into the staging, the journals before the database.
//! 2. The installation's items come back from `restore-previous/`, the database before the
//!    journals. Nothing is ever renamed over something else.
//!    The installation's plugins come back as well (`super::plugins`).
//! 3. The staging as a whole becomes `restore-failed/`, in one rename, and the record is written.
//!    The installation is complete by then, so neither may stop the start: both only warn.
//! 4. The marker goes, which ends the roll-back, then the empty `restore-previous/`.
//!
//! Before 1.64 the restored items went to `restore-failed/` one by one while the staging stayed
//! empty, and a second pass took the installation for the restored state. What such a roll-back
//! left is recognised by its unfinished `restore-failed/` and brought into the order above first;
//! a state that shows nothing for certain is an error that names the folders, and nothing moves.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use rd_core::Timestamp;
use rd_files::durable::{exists, remove_any, sync_directory};

use super::cutover::{
    FAILURE_FILE, FailedRestore, Item, Items, Layout, PendingRestore, Phase, read_failure,
    read_marker, rename, write_atomically,
};
use super::{plugins, user_files};

/// What the files on disk say about the live installation.
enum Found {
    /// No live item is the restore's; only what was set aside may have to come back.
    Original,
    /// `restore-previous/` is older than this installation, whose switch never began.
    Leftover,
    /// A live item that is not in the staging is the restore's.
    Restored,
    /// The same, once what an older roll-back put into `restore-failed/` is in the staging again.
    OldRollBack,
}

/// Puts the previous installation back and keeps the restored state in `restore-failed/` with
/// `reason`. Works from any point of a switch, and from any point of a roll-back that stopped.
///
/// # Errors
///
/// When a rename fails or the files do not show whose they are; the start must then not go on.
/// Nothing is lost, and the next start tries again.
pub fn roll_back(layout: &Layout, reason: &str) -> Result<Option<PendingRestore>> {
    let pending = read_marker(layout).ok().flatten();
    let items = layout.items();
    // Of this very restore, by a pass that stopped after writing it; its reason is the true one.
    let recorded = read_failure(layout).filter(|record| {
        pending
            .as_ref()
            .is_some_and(|pending| record.failed_at >= pending.staged_at)
    });
    let found = look(layout, &items, pending.as_ref(), recorded.is_some()).with_context(|| {
        format!(
            "the restore in {} cannot be undone by itself; nothing was moved. The installation is \
             in the data directory, in restore-previous or in restore-failed",
            layout.data().display()
        )
    })?;
    if matches!(found, Found::Restored | Found::OldRollBack) {
        fs::create_dir_all(layout.staged())?;
        if matches!(found, Found::OldRollBack) {
            take_over(&items)?;
        }
        take_out(&items, pending.as_ref())?;
        sync_directory(&layout.staged());
        sync_directory(layout.data());
    }
    if !matches!(found, Found::Leftover) {
        put_back(&items)?;
        sync_directory(layout.data());
        sync_directory(&layout.previous());
    }
    plugins::roll_back(layout)?;
    anyhow::ensure!(
        exists(&items.database.live),
        "the roll-back left no database at {}",
        items.database.live.display()
    );
    // Beside a leftover the staging is what shows that the live database is the installation's; it
    // stays until the marker is gone, and the next start removes both.
    if !matches!(found, Found::Leftover) {
        keep_restored(layout)?;
    }
    record_failure(layout, reason, pending.as_ref(), recorded);
    rd_core::failpoint!("restore.before_rollback_committed", || anyhow::anyhow!(
        "crash point"
    ));
    remove_any(&layout.marker())?;
    sync_directory(layout.data());
    rd_core::failpoint!("restore.after_rollback_committed", || anyhow::anyhow!(
        "crash point"
    ));
    if pending
        .as_ref()
        .is_some_and(|pending| pending.of_new_installation)
    {
        forget_restored(layout);
    }
    // Only ever an empty folder: whatever else is in it is not this roll-back's to delete.
    if exists(&layout.previous())
        && let Err(error) = fs::remove_dir(layout.previous())
    {
        tracing::warn!(%error, "the folder of the previous installation could not be removed");
    }
    Ok(pending)
}

/// Decides whose the live items are, and moves nothing.
fn look(
    layout: &Layout,
    items: &Items,
    pending: Option<&PendingRestore>,
    recorded: bool,
) -> Result<Found> {
    let database = &items.database;
    let live = exists(&database.live);
    let aside = exists(&database.aside);
    anyhow::ensure!(live || aside, "there is no database to go back to");
    if !exists(&layout.staged()) {
        if !aside {
            // The switch never began, or an earlier pass put everything back.
            anyhow::ensure!(
                !all(items).any(|item| exists(&item.live) && exists(&item.aside)),
                "the staging is gone and an item is there twice"
            );
            return Ok(Found::Original);
        }
        // A finished switch leaves the staging empty, and somebody may have removed it. After an
        // unfinished one, a folder without a previous copy may be the restore's or not.
        anyhow::ensure!(
            pending.is_some_and(|pending| pending.phase == Phase::Switched)
                || items
                    .folders
                    .iter()
                    .all(|folder| exists(&folder.aside) || !exists(&folder.live)),
            "the staging is gone in the middle of a switch"
        );
    }
    if exists(&database.staged) {
        if live && aside {
            // No switch and no roll-back leaves all three.
            anyhow::ensure!(
                !items
                    .journals
                    .iter()
                    .any(|journal| exists(&journal.aside) && !exists(&journal.live)),
                "a journal was set aside from beside a database that was not"
            );
            return Ok(Found::Leftover);
        }
        return Ok(Found::Restored);
    }
    look_for_old_roll_back(layout, items, pending, recorded)
}

/// The restored database left the staging and is not back in it: either nothing was rolled back
/// yet, or a version before 1.64 began to. That one emptied `restore-failed/`, moved the journals,
/// the database and the folders in this order, and wrote its record last.
fn look_for_old_roll_back(
    layout: &Layout,
    items: &Items,
    pending: Option<&PendingRestore>,
    recorded: bool,
) -> Result<Found> {
    let database = &items.database;
    let in_failed = exists(&database.old_failed);
    let has_record = exists(&layout.failed().join(FAILURE_FILE));
    if !exists(&database.aside) {
        // The database is back already, if its counterpart is where that version put it.
        anyhow::ensure!(
            in_failed && (recorded || !has_record || pending.is_none()),
            "neither the previous nor the restored database is where a restore puts it"
        );
        return Ok(Found::OldRollBack);
    }
    if !exists(&database.live) {
        return Ok(if in_failed && !has_record {
            Found::OldRollBack
        } else {
            Found::Restored
        });
    }
    // With the database still to come only journals can have moved; anything else in the folder is
    // what is left of an earlier restore's.
    let begun = exists(&layout.failed())
        && !has_record
        && !in_failed
        && !items
            .folders
            .iter()
            .any(|folder| exists(&folder.old_failed));
    if !begun {
        return Ok(Found::Restored);
    }
    for journal in &items.journals {
        anyhow::ensure!(
            !exists(&journal.live)
                || exists(&journal.aside)
                || exists(&journal.old_failed)
                || exists(&journal.staged),
            "{} may belong to either database",
            journal.live.display()
        );
    }
    Ok(Found::OldRollBack)
}

/// Every item every restore brings, the database last.
fn all(items: &Items) -> impl Iterator<Item = &Item> {
    items
        .journals
        .iter()
        .chain(&items.folders)
        .chain(std::iter::once(&items.database))
}

/// Moves what an older roll-back put into `restore-failed/` into the staging. The database goes
/// last: until then a further pass still recognises the state.
fn take_over(items: &Items) -> Result<()> {
    for item in all(items) {
        // An item in both live places was not touched yet.
        let touched = !(exists(&item.live) && exists(&item.aside));
        if touched && exists(&item.old_failed) && !exists(&item.staged) {
            into_staging(&item.old_failed, item)?;
        }
    }
    Ok(())
}

/// Takes the restored items out of the installation. The journals go while the database is still
/// there; once it is in the staging, every journal is the installation's.
fn take_out(items: &Items, pending: Option<&PendingRestore>) -> Result<()> {
    if !exists(&items.database.staged) {
        for journal in &items.journals {
            if exists(&journal.live) && !exists(&journal.staged) {
                into_staging(&journal.live, journal)?;
            }
        }
    }
    for item in std::iter::once(&items.database).chain(&items.folders) {
        if exists(&item.live) && !exists(&item.staged) {
            into_staging(&item.live, item)?;
        }
    }
    for item in &items.user {
        if user_files::is_restored(item, pending) {
            into_staging(&item.live, item)?;
        }
    }
    Ok(())
}

fn into_staging(from: &Path, item: &Item) -> Result<()> {
    rename(from, &item.staged)?;
    rd_core::failpoint!("restore.after_restored_taken_out", || anyhow::anyhow!(
        "crash point"
    ));
    Ok(())
}

/// Brings back what the switch set aside, the database before its journals: a journal beside no
/// database could be taken for the restored one's.
fn put_back(items: &Items) -> Result<()> {
    for item in std::iter::once(&items.database)
        .chain(&items.journals)
        .chain(&items.folders)
        .chain(&items.user)
    {
        if exists(&item.aside) && !exists(&item.live) {
            rename(&item.aside, &item.live)?;
            rd_core::failpoint!("restore.after_previous_put_back", || anyhow::anyhow!(
                "crash point"
            ));
        }
    }
    Ok(())
}

/// Turns the staging into `restore-failed/`, in place of an earlier failure's. The installation
/// is complete, so a folder that cannot move is a warning; the next start removes it. An error
/// only at a crash point.
fn keep_restored(layout: &Layout) -> Result<()> {
    let staged = layout.staged();
    if !exists(&staged) {
        return Ok(());
    }
    let failed = layout.failed();
    let kept = remove_any(&failed);
    rd_core::failpoint!("restore.after_earlier_failure_removed", || anyhow::anyhow!(
        "crash point"
    ));
    if let Err(error) = kept.and_then(|()| rename(&staged, &failed)) {
        tracing::warn!(%error, "the restored state that did not start could not be kept");
    }
    sync_directory(layout.data());
    rd_core::failpoint!("restore.after_failed_kept", || anyhow::anyhow!(
        "crash point"
    ));
    Ok(())
}

/// Removes what `restore-failed/` keeps beside the record. After the roll-back is over, so a stop
/// in between leaves no more than any other roll-back does.
fn forget_restored(layout: &Layout) {
    let Ok(entries) = fs::read_dir(layout.failed()) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name() != FAILURE_FILE
            && let Err(error) = remove_any(&entry.path())
        {
            tracing::warn!(%error, "a part of the restored state that did not start could not be removed");
        }
    }
}

/// Writes why the restored state was put aside. A disk too full for it must not keep the
/// installation from starting; the reason is in the log as well.
fn record_failure(
    layout: &Layout,
    reason: &str,
    pending: Option<&PendingRestore>,
    recorded: Option<FailedRestore>,
) {
    let failed = layout.failed();
    let record = recorded.unwrap_or_else(|| FailedRestore {
        failed_at: Timestamp::now(),
        reason: reason.to_owned(),
        archive_name: pending.map(|pending| pending.archive_name.clone()),
    });
    let written = fs::create_dir_all(&failed)
        .map_err(anyhow::Error::from)
        .and_then(|()| Ok(serde_json::to_vec_pretty(&record)?))
        .and_then(|bytes| write_atomically(&failed.join(FAILURE_FILE), &bytes));
    if let Err(error) = written {
        tracing::warn!(%error, %reason, "why the restored state was put aside could not be recorded");
    }
}
