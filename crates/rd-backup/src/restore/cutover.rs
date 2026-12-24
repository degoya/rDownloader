//! Switching an installation to a restored state (RD-160-03).
//!
//! The running service never replaces its own database. A restore stages the restored state
//! beside the live one and leaves a marker; the switch happens at the next start, before the
//! database is opened, by renames inside the data directory:
//!
//! 1. **Staged.** `restore-staged/` holds the database copy, `torrent-session/` and `torrents/`
//!    (both always present, empty when the backup had none), and `restore-pending.json` says
//!    `staged`. Nothing live has changed.
//! 2. **Switch** ([`switch`]). Every live item — the database's journals, the database, the two
//!    torrent folders — is renamed into `restore-previous/`, and the staged one into its place.
//!    Each step looks at what is where, so a switch stopped anywhere is finished by the next
//!    start (crash point `restore.after_live_set_aside`). The marker then says `switched`.
//! 3. **First start.** The service opens the restored database. Once the start completed,
//!    [`finish`] removes the marker, then `restore-previous/` and what is left of the staging.
//!
//! The user's own scripts and the archive password list go the same way when the backup has them,
//! with exceptions of their own (`user_files`): what they replace is kept, not removed.
//!
//! **The previous installation stays startable until then.** A restored database that does not
//! open is put back by [`roll_back`] in the same start; a start that ended without reaching
//! [`finish`] leaves the marker at `switched`, and the next start rolls back rather than trying
//! the restored state again. A roll-back can stop anywhere too and is finished by the next start
//! (RD-1640-12). A rolled-back state is kept in `restore-failed/` with the reason, for the
//! interface to report, until it is dismissed.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rd_core::Timestamp;
use rd_files::durable::{exists, remove_any, sync_directory};
use serde::{Deserialize, Serialize};

pub use super::roll_back::roll_back;
use super::user_files;
pub use super::user_files::USER_FILES;

/// Below the data directory: the throwaway unpacks of previews and test restores.
pub(crate) const WORK_DIR: &str = "restore-work";
/// Below the data directory: uploaded archives, until used or the next start.
pub(crate) const UPLOADS_DIR: &str = "restore-uploads";
/// Below the data directory: the restored state waiting for the next start.
pub(crate) const STAGED_DIR: &str = "restore-staged";
/// Below the data directory: the live state set aside by the switch, until the first start.
pub const PREVIOUS_DIR: &str = "restore-previous";
/// Below the data directory: a restored state that did not start, and why.
pub(crate) const FAILED_DIR: &str = "restore-failed";
/// Below the data directory: the marker the start honours.
pub const MARKER: &str = "restore-pending.json";
/// Inside [`FAILED_DIR`]: why the restored state was put aside.
pub(crate) const FAILURE_FILE: &str = "outcome.json";
/// The database copy's name inside the staging, as the archive names it.
pub(crate) const STAGED_DATABASE: &str = crate::manifest::DATABASE_PART;
/// The torrent folders, by the names the torrent service gives them below the data directory.
pub(crate) const TORRENT_FOLDERS: [&str; 2] = ["torrent-session", "torrents"];

/// Where an installation's state lies: the data directory and the database file in it.
#[derive(Clone, Debug)]
pub struct Layout {
    data: PathBuf,
    database: PathBuf,
}

impl Layout {
    /// The layout of the installation whose database is `database`; its folder is the data
    /// directory, as everywhere else.
    #[must_use]
    pub fn new(database: &Path) -> Self {
        let data = database
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        Self {
            data,
            database: database.to_path_buf(),
        }
    }

    #[must_use]
    pub fn data(&self) -> &Path {
        &self.data
    }

    #[must_use]
    pub fn staged(&self) -> PathBuf {
        self.data.join(STAGED_DIR)
    }

    #[must_use]
    pub fn work(&self) -> PathBuf {
        self.data.join(WORK_DIR)
    }

    #[must_use]
    pub fn uploads(&self) -> PathBuf {
        self.data.join(UPLOADS_DIR)
    }

    #[must_use]
    pub fn previous(&self) -> PathBuf {
        self.data.join(PREVIOUS_DIR)
    }

    #[must_use]
    pub fn failed(&self) -> PathBuf {
        self.data.join(FAILED_DIR)
    }

    #[must_use]
    pub fn marker(&self) -> PathBuf {
        self.data.join(MARKER)
    }

    /// Everything the switch moves, with every place it can be in.
    pub(super) fn items(&self) -> Items {
        let database = self
            .database
            .file_name()
            .map_or_else(|| OsString::from("rdownloader.sqlite3"), OsStr::to_owned);
        let item = |live: &OsStr, staged: &OsStr| Item {
            live: self.data.join(live),
            staged: self.staged().join(staged),
            aside: self.previous().join(live),
            old_failed: self.failed().join(live),
        };
        let journal = |suffix: &str| {
            let mut live = database.clone();
            live.push(suffix);
            item(&live, OsStr::new(&format!("{STAGED_DATABASE}{suffix}")))
        };
        Items {
            journals: ["-journal", "-wal", "-shm"].map(journal),
            database: item(&database, OsStr::new(STAGED_DATABASE)),
            folders: TORRENT_FOLDERS.map(|folder| item(OsStr::new(folder), OsStr::new(folder))),
            user: USER_FILES.map(|name| item(OsStr::new(name), OsStr::new(name))),
        }
    }
}

/// One file or folder of an installation, and where the switch and the roll-back put it.
pub(super) struct Item {
    pub(super) live: PathBuf,
    /// The restored one, before the switch and again once a roll-back took it out.
    pub(super) staged: PathBuf,
    /// The installation's own one, set aside.
    pub(super) aside: PathBuf,
    /// Where a roll-back before 1.64 put the restored one.
    pub(super) old_failed: PathBuf,
}

/// The [`Item`]s of an installation.
pub(super) struct Items {
    /// Never staged: a journal belongs to the database it was written for, and SQLite would
    /// apply one it finds beside another database.
    pub(super) journals: [Item; 3],
    pub(super) database: Item,
    pub(super) folders: [Item; 2],
    /// The scripts folder and the password list, there only when the backup has them.
    pub(super) user: [Item; 2],
}

/// Where a restore stands.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Staged; the next start switches.
    Staged,
    /// Switched; the start that switched has not completed yet.
    Switched,
}

/// The marker: what is staged, and what a discard or a roll-back has to clean up.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PendingRestore {
    pub phase: Phase,
    pub staged_at: Timestamp,
    /// The archive's file name, for the interface.
    pub archive_name: String,
    /// When the backup was made, and by which version.
    pub backup_created_at: Timestamp,
    pub app_version: String,
    /// References this restore put into the secret store; removed again if it never starts.
    #[serde(default)]
    pub minted_secrets: Vec<String>,
    /// Which of [`USER_FILES`] the restore brings; [`stage`] fills it in.
    #[serde(default)]
    pub user_files: Vec<String>,
}

/// Why a restored state was put aside.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct FailedRestore {
    pub failed_at: Timestamp,
    pub reason: String,
    pub archive_name: Option<String>,
}

/// What the start found and did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cutover {
    /// No restore was waiting.
    Nothing,
    /// The restored state is in place; [`finish`] once the start completed.
    Switched(PendingRestore),
    /// The restored state was put aside and the previous one is back.
    RolledBack {
        pending: Option<PendingRestore>,
        reason: String,
    },
}

/// How long a rename waits for a handle that is still being closed (Windows only): a database
/// that failed to open closes its handle on SQLite's worker thread, shortly after
/// `Database::open` has returned the error, and the roll-back right after it met "used by
/// another process" (os error 32).
const RELEASE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

pub(super) fn rename(from: &Path, to: &Path) -> Result<()> {
    rd_files::durable::rename(from, to, RELEASE_WAIT)
}

pub(super) fn write_atomically(path: &Path, bytes: &[u8]) -> Result<()> {
    rd_files::durable::write_atomically(path, bytes, RELEASE_WAIT)
}

fn write_marker(layout: &Layout, pending: &PendingRestore) -> Result<()> {
    write_atomically(&layout.marker(), &serde_json::to_vec_pretty(pending)?)
}

/// The marker, if a restore is waiting or switching.
///
/// # Errors
///
/// When the marker exists and cannot be read.
pub fn read_marker(layout: &Layout) -> Result<Option<PendingRestore>> {
    match fs::read(layout.marker()) {
        Ok(bytes) => Ok(Some(
            serde_json::from_slice(&bytes).context("read the restore marker")?,
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).context("read the restore marker"),
    }
}

/// The record of a restored state that was put aside, if one is kept.
#[must_use]
pub fn read_failure(layout: &Layout) -> Option<FailedRestore> {
    let bytes = fs::read(layout.failed().join(FAILURE_FILE)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Moves a finished staging folder into place and writes the marker: the service side's last
/// step. `prepared` must hold the database copy; the torrent folders are created when missing.
///
/// # Errors
///
/// `a restore is already waiting` when one is staged, or when a step fails; nothing is left
/// half-staged then.
pub fn stage(layout: &Layout, prepared: &Path, pending: &PendingRestore) -> Result<()> {
    anyhow::ensure!(
        read_marker(layout)?.is_none() && !exists(&layout.staged()),
        "a restore is already waiting for the next start"
    );
    anyhow::ensure!(
        prepared.join(STAGED_DATABASE).is_file(),
        "the prepared restore has no database"
    );
    for folder in TORRENT_FOLDERS {
        fs::create_dir_all(prepared.join(folder))?;
    }
    clear_leftovers(layout)?;
    let user_files = user_files::brought(prepared);
    rename(prepared, &layout.staged())?;
    sync_directory(layout.data());
    let marker = PendingRestore {
        phase: Phase::Staged,
        user_files,
        ..pending.clone()
    };
    if let Err(error) = write_marker(layout, &marker) {
        if let Err(cleanup) = remove_any(&layout.staged()) {
            tracing::debug!(error = %cleanup, "a staged restore without its marker could not be removed");
        }
        return Err(error);
    }
    Ok(())
}

/// Removes what an earlier restore left and a roll-back of the coming one would have to tell from
/// its own: a `restore-previous/` that could not go when that restore was finished, and a
/// `restore-failed/` without its record, which nothing shows.
fn clear_leftovers(layout: &Layout) -> Result<()> {
    if exists(&layout.database) {
        user_files::keep(layout)?;
        remove_any(&layout.previous())?;
    }
    let failed = layout.failed();
    if exists(&failed) && !exists(&failed.join(FAILURE_FILE)) {
        remove_any(&failed)?;
    }
    Ok(())
}

/// Removes a restore that has not switched yet and returns its marker, so the caller can take
/// its secrets out of the store again. A kept failure record goes with it.
///
/// # Errors
///
/// When the restore already switched (only a start can undo that), or a removal fails.
pub fn discard(layout: &Layout) -> Result<Option<PendingRestore>> {
    let pending = read_marker(layout)?;
    anyhow::ensure!(
        pending
            .as_ref()
            .is_none_or(|pending| pending.phase == Phase::Staged),
        "the restore is being switched; only the next start can finish or undo it"
    );
    remove_any(&layout.marker())?;
    remove_any(&layout.staged())?;
    remove_any(&layout.failed())?;
    Ok(pending)
}

/// The switch itself: sets every live item aside and puts the staged one in its place, then
/// marks the marker `switched`. Idempotent — a switch stopped anywhere is finished by running
/// it again. What [`apply_pending`] runs; public for the crash matrix.
///
/// # Errors
///
/// When a rename fails or the items are in a state no switch leaves them in.
pub fn switch(layout: &Layout, pending: &PendingRestore) -> Result<()> {
    let items = layout.items();
    let database = &items.database;
    // Asked before anything moves. Without a restored database there is nothing to switch to, and
    // going on would only take the installation's journals away from it.
    if exists(&database.staged) {
        anyhow::ensure!(
            !(exists(&database.live) && exists(&database.aside)),
            "{} and its previous copy both exist; the switch cannot tell them apart",
            database.live.display()
        );
    } else {
        anyhow::ensure!(
            exists(&layout.staged()) && exists(&database.live) && exists(&database.aside),
            "the staged restore has no database"
        );
    }
    fs::create_dir_all(layout.previous())?;
    // A roll-back before 1.64 that stopped at once left it empty; it must not speak for this one.
    if let Err(error) = fs::remove_dir(layout.failed()) {
        tracing::trace!(%error, "no empty folder of a failed restore to remove");
    }
    for item in &items.journals {
        set_aside(item)?;
    }
    for item in std::iter::once(database).chain(&items.folders) {
        // Only while the restored one still waits in the staging: once it left it, it is the live
        // one.
        if exists(&item.staged) {
            set_aside(item)?;
            rename(&item.staged, &item.live)?;
        }
    }
    for item in &items.user {
        user_files::switch(item)?;
    }
    sync_directory(layout.data());
    write_marker(
        layout,
        &PendingRestore {
            phase: Phase::Switched,
            ..pending.clone()
        },
    )
}

fn set_aside(item: &Item) -> Result<()> {
    if exists(&item.live) {
        anyhow::ensure!(
            !exists(&item.aside),
            "{} and its previous copy both exist; the switch cannot tell them apart",
            item.live.display()
        );
        rename(&item.live, &item.aside)?;
        rd_core::failpoint!("restore.after_live_set_aside", || anyhow::anyhow!(
            "crash point"
        ));
    }
    Ok(())
}

/// What the start runs before it opens the database: empties the throwaway folders, switches
/// a staged restore, and rolls back one whose first start never completed.
///
/// # Errors
///
/// When a roll-back itself fails, or the only database there is lies in `restore-previous/`: then
/// the installation is in no state to start, and nothing was removed. The next start tries again.
pub fn apply_pending(layout: &Layout) -> Result<Cutover> {
    for folder in [layout.work(), layout.uploads()] {
        if let Err(error) = remove_any(&folder) {
            tracing::warn!(%error, "a restore folder could not be emptied");
        }
    }
    let pending = match read_marker(layout) {
        Ok(pending) => pending,
        Err(error) => {
            let reason = format!("the restore marker is unreadable: {error:#}");
            let pending = roll_back(layout, &reason)?;
            return Ok(Cutover::RolledBack { pending, reason });
        }
    };
    let Some(pending) = pending else {
        let database = layout.items().database;
        anyhow::ensure!(
            exists(&database.live) || !exists(&database.aside),
            "there is no {}, but a restore set one aside: {}",
            database.live.display(),
            database.aside.display()
        );
        // A staging without its marker was never complete; a previous state without one is
        // what a completed restore left when it stopped while cleaning up.
        remove_leftovers(layout);
        return Ok(Cutover::Nothing);
    };
    match pending.phase {
        Phase::Staged => match switch(layout, &pending) {
            Ok(()) => {
                tracing::info!(archive = %pending.archive_name, "the restored state is in place");
                Ok(Cutover::Switched(pending))
            }
            Err(error) => {
                let reason = format!("the switch to the restored state failed: {error:#}");
                tracing::error!(%reason, "the previous installation is put back");
                let pending = roll_back(layout, &reason)?;
                Ok(Cutover::RolledBack { pending, reason })
            }
        },
        Phase::Switched => {
            let reason = "the first start with the restored state did not complete".to_owned();
            tracing::error!(%reason, "the previous installation is put back");
            let pending = roll_back(layout, &reason)?;
            Ok(Cutover::RolledBack { pending, reason })
        }
    }
}

/// The first start with the restored state completed: the marker goes first, which commits
/// the restore, then the previous state and the empty staging, except for the scripts and the
/// password list the restore replaced: they are kept in the data directory.
///
/// # Errors
///
/// When the marker cannot be removed; leftovers are only warned about, the next start removes
/// them.
pub fn finish(layout: &Layout) -> Result<()> {
    remove_any(&layout.marker())?;
    sync_directory(layout.data());
    rd_core::failpoint!("restore.before_user_files_kept", || anyhow::anyhow!(
        "crash point"
    ));
    remove_leftovers(layout);
    Ok(())
}

/// Removes the folders of a restore that is over, once the person's own files are out of them.
/// Neither may stop a start: what stays is the next start's.
fn remove_leftovers(layout: &Layout) {
    if let Err(error) = user_files::keep(layout) {
        tracing::warn!(%error, "scripts or a password list could not be put away; the folder stays");
        return;
    }
    for folder in [layout.previous(), layout.staged()] {
        if let Err(error) = remove_any(&folder) {
            tracing::warn!(%error, "a leftover restore folder could not be removed");
        }
    }
}
