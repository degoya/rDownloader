//! What a start does with the update its journal records (RD-180-02), before it opens the
//! database: the one place an update stopped by a crash, a killed updater or a power cut ends.
//!
//! Nothing here acts while the updater runs (its lock is held): the start it made is the new
//! version it is about to prove. Nothing acts either when this executable is not the one in the
//! journal's program folder — a build from source sharing the data, say.
//!
//! | Journal | The start |
//! | --- | --- |
//! | `handed`, `stopping`, `staged` | nothing live changed: removes the staging, records `update.interrupted` |
//! | `rolling_back` with `restored` | the previous version is back and may have run since: records why the update was taken back, touches nothing |
//! | `switching`, `rolling_back` (portable) | takes the switch back, puts the database copy back if the new version had started, records `update.interrupted`, and restarts as the old version if this is not it |
//! | `switching` (MSI) | Windows Installer finished or undid its own transaction: this version tells which |
//! | `switched`, this is the new version | first such start: may prove it ([`confirm_started`]); a second one (the first never answered) takes it back like a failed health check |
//! | `verified` | removes `.previous/` and the other leftovers, once |
//! | `rolled_back`, `failed` | removes the leftovers, once — except after `update.rollback_failed`, whose files the manual recovery needs |
//!
//! After an ended update every start also sweeps `<install>/.trash/` ([`trash::sweep`]): what a
//! program still running from it held at the last start goes once that program has ended.

use std::path::{Path, PathBuf};

use anyhow::Result;

use super::{Journal, Phase, portable, remove_any, steps, trash, updater_running};
use crate::InstallKind;

/// What the start does next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Recovery {
    /// Start as usual.
    Continue,
    /// The program files were put back to the version before the update, and this process is
    /// the newer one: start this executable with the same arguments instead and end.
    Restart(PathBuf),
}

/// Ends or continues an update the journal in `data` records; see the module documentation.
/// `executable` is the running one, `running_version` its version.
///
/// # Errors
///
/// When the journal is unreadable or a roll-back fails; the start must not go on then, because
/// the program folder may hold two versions at once.
pub fn recover_at_start(data: &Path, executable: &Path, running_version: &str) -> Result<Recovery> {
    let Some(mut journal) = Journal::read(data)? else {
        return Ok(Recovery::Continue);
    };
    if updater_running(data) || !runs_from(&journal, executable) {
        return Ok(Recovery::Continue);
    }
    let is_portable = journal.plan.kind == InstallKind::Portable;
    let is_new = running_version == journal.plan.target_version;
    match journal.phase {
        Phase::Handed | Phase::Stopping | Phase::Staged => {
            let _ = remove_any(&journal.staged_dir());
            journal.end(
                Phase::Failed,
                "update.interrupted",
                "the updater ended before it changed the program",
            )?;
            Ok(Recovery::Continue)
        }
        Phase::RollingBack if journal.restored => {
            end_restored(&mut journal)?;
            Ok(Recovery::Continue)
        }
        Phase::Switching | Phase::RollingBack if is_portable => {
            tracing::warn!(target = %journal.plan.target_version, "an interrupted update is taken back");
            // A roll-back the updater began keeps its reason; a switch it never finished is
            // the interruption itself.
            let (code, detail) = match (journal.phase, journal.reason.clone()) {
                (Phase::RollingBack, Some(reason)) => {
                    (reason, journal.detail.clone().unwrap_or_default())
                }
                _ => (
                    "update.interrupted".to_owned(),
                    "the update was interrupted while the program files were being switched"
                        .to_owned(),
                ),
            };
            take_back(&mut journal, &code, &detail)?;
            Ok(restart_unless(&journal, running_version))
        }
        Phase::Switching | Phase::RollingBack => {
            // Windows Installer finished or undid its own transaction; this version tells which.
            if is_new {
                journal.start_attempts += 1;
                journal.advance(Phase::Switched)?;
            } else {
                journal.end(
                    Phase::Failed,
                    "update.interrupted",
                    "the updater ended while the installer ran; the previous version is installed",
                )?;
            }
            Ok(Recovery::Continue)
        }
        Phase::Switched if is_new => {
            if journal.start_attempts == 0 || !is_portable {
                journal.start_attempts += 1;
                journal.write()?;
                return Ok(Recovery::Continue);
            }
            tracing::error!(target = %journal.plan.target_version, "the new version's first start never answered; the previous version is put back");
            journal.new_started = true;
            take_back(
                &mut journal,
                "update.not_confirmed",
                "the new version did not answer after it was started",
            )?;
            Ok(restart_unless(&journal, running_version))
        }
        Phase::Switched => Ok(Recovery::Continue),
        Phase::Verified | Phase::RolledBack | Phase::Failed => {
            trash::sweep(&journal.plan.install_dir);
            let keep = journal.reason.as_deref() == Some("update.rollback_failed");
            let proven = journal.phase != Phase::Verified || is_new;
            if !journal.cleaned && !keep && proven {
                steps::clean_up(&journal);
                journal.cleaned = true;
                journal.write()?;
            }
            Ok(Recovery::Continue)
        }
    }
}

/// The program that runs answers and the updater is gone, so nobody else ends the update: the new
/// version is proven by that, and the previous one ends a way back that only waited for its start.
/// Returns whether this ended an update.
///
/// A new version the updater had given up is proven too (RD-1650-26): the updater stops it before
/// it moves a file, so a version that still runs and answers was never taken back, and the next
/// start would put the older database over what it writes from now on.
///
/// # Errors
///
/// When the journal cannot be read or written.
pub fn confirm_started(data: &Path, running_version: &str) -> Result<bool> {
    // Asked before the journal is read: what an updater that ends writes last is then in it.
    if updater_running(data) {
        return Ok(false);
    }
    let Some(mut journal) = Journal::read(data)? else {
        return Ok(false);
    };
    if !awaits_answer(&journal, running_version) {
        return Ok(false);
    }
    if journal.restored {
        end_restored(&mut journal)?;
        return Ok(true);
    }
    journal.reason = None;
    journal.detail = None;
    journal.advance(Phase::Verified)?;
    tracing::info!(
        version = running_version,
        "the update is proven by this start"
    );
    Ok(true)
}

/// Whether an answer of `running_version` ends the update of `journal`, if its updater does not
/// ([`confirm_started`]).
#[must_use]
pub fn awaits_answer(journal: &Journal, running_version: &str) -> bool {
    let plan = &journal.plan;
    match journal.phase {
        Phase::Switched => plan.target_version == running_version,
        Phase::RollingBack if journal.restored => plan.from_version == running_version,
        Phase::RollingBack => plan.target_version == running_version,
        _ => false,
    }
}

/// Ends a way back whose updater did not come to it, with the reason it recorded.
fn end_restored(journal: &mut Journal) -> Result<()> {
    let code = journal.reason.clone();
    let detail = journal.detail.clone().unwrap_or_default();
    journal.end(
        Phase::RolledBack,
        code.as_deref().unwrap_or("update.interrupted"),
        detail,
    )
}

/// Whether the copies kept for taking the last update back may thin out (RD-1240-34): no update
/// is recorded, or the last one is `verified` for the version running now and no updater runs.
/// An update still waiting for its proof, rolled back or failed keeps them all, and so does a
/// journal that cannot be read.
#[must_use]
pub fn update_proven(data: &Path, running_version: &str) -> bool {
    if updater_running(data) {
        return false;
    }
    match Journal::read(data) {
        Ok(None) => true,
        Ok(Some(journal)) => {
            journal.phase == Phase::Verified && journal.plan.target_version == running_version
        }
        Err(_) => false,
    }
}

/// Rolls the portable switch back, the database copy with it if the new version ran, and ends the
/// journal; a failure ends it as `update.rollback_failed` and is returned.
fn take_back(journal: &mut Journal, code: &str, detail: &str) -> Result<()> {
    journal.phase = Phase::RollingBack;
    journal.write()?;
    let result = portable::roll_back(journal).and_then(|()| steps::finish_way_back(journal));
    match result {
        Ok(()) => journal.end(Phase::RolledBack, code, detail),
        Err(error) => {
            journal.end(
                Phase::Failed,
                "update.rollback_failed",
                format!("{detail}; taking it back failed: {error:#}"),
            )?;
            Err(error)
        }
    }
}

fn restart_unless(journal: &Journal, running_version: &str) -> Recovery {
    if running_version == journal.plan.from_version {
        Recovery::Continue
    } else {
        Recovery::Restart(journal.executable())
    }
}

/// Whether `executable` is the program in the journal's folder.
fn runs_from(journal: &Journal, executable: &Path) -> bool {
    let canonical = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    executable
        .parent()
        .is_some_and(|folder| canonical(folder) == canonical(&journal.plan.install_dir))
}

#[cfg(test)]
#[path = "recover_tests.rs"]
mod tests;
