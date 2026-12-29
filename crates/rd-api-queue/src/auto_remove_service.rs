//! Removes finished packages once they have been finished long enough (RD-094-01).
//!
//! The interface has always had a "clear completed" button, but it only ever helped somebody
//! who was looking at the queue. A machine that downloads unattended accumulates finished
//! packages until the list is useless, so this does the same thing on a delay.
//!
//! Deliberately the same removal path the button uses, rather than a direct delete: part files
//! and empty package directories are cleaned up there, and an automatic removal must not leave
//! anything a manual one would not.
//!
//! A delay of 0 hours removes a package as soon as nothing is left to do for it, and that is a
//! path of its own ([`now`], RD-1730-05): an hour is long enough for everything that follows a
//! download, no time at all is not.

#[path = "auto_remove_service/now.rs"]
mod now;

use std::{collections::HashSet, time::Duration};

use rd_core::{
    DownloadFile, DownloadPackage, DownloadState, PackageId, PackageState, SignedDuration,
    Timestamp,
};

use crate::{AppState, dto::SettingsResponse};

/// Checked every minute: the delay is measured in hours, so nothing is gained by looking more
/// often -- a delay of 0 does not wait for it (`now`) -- and a pass that finds the feature
/// switched off costs one settings read.
const TICK: Duration = Duration::from_secs(60);

/// Starts the removal loop, which ends with the stop (RD-1560-08).
pub fn start(state: AppState) {
    // Before the first pass, so that no end of work falls between the two.
    let mut work = state.database.watch_package_work();
    rd_api_core::background::supervised("auto_remove", async move {
        let shutdown = state.runtime.shutdown.clone();
        let mut ticks = rd_api_core::background::Ticks::new(Duration::ZERO, TICK, shutdown);
        loop {
            let cause = tokio::select! {
                biased;
                running = ticks.next() => {
                    if !running {
                        return;
                    }
                    Cause::Tick
                }
                changed = work.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    Cause::WorkEnded
                }
            };
            if let Err(error) = run_once(&state, cause).await {
                tracing::warn!(%error, "finished packages could not be removed");
            }
        }
    });
}

/// Why a pass runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Cause {
    /// The minute is over.
    Tick,
    /// Something a finished package waited for came to its end; only a delay of 0 hours asks.
    WorkEnded,
}

/// One pass over the queue.
async fn run_once(state: &AppState, cause: Cause) -> anyhow::Result<()> {
    // Re-read every pass, like the other supervisors, so a change applies without a restart.
    let settings = match crate::settings_store::stored_settings(&state.database).await {
        Ok(settings) => settings,
        Err(error) => anyhow::bail!("{}", error.message()),
    };
    if !settings.auto_remove_finished {
        return Ok(());
    }
    let at_once = settings.auto_remove_delay_hours == 0;
    if cause == Cause::WorkEnded && !at_once {
        return Ok(());
    }
    let packages = state.database.list_packages().await?;
    let downloads = state.database.list_downloads().await?;
    let pending = state.queue.extraction.pending().await;
    let due = due_packages(&packages, &downloads, &pending, &settings, Timestamp::now());
    if due.is_empty() {
        return Ok(());
    }
    if at_once {
        let due = packages
            .iter()
            .filter(|package| due.contains(&package.id))
            .collect();
        return now::remove(state, due, settings.auto_remove_keep_failed).await;
    }
    let count = due.len();
    // Never forced: `due_packages` only ever hands over settled packages, and a race
    // that started one again must lose against the person who started it.
    match crate::package_handlers::remove_packages(state, due, false).await {
        Ok(removed) => tracing::info!(removed, of = count, "finished packages removed"),
        Err(error) => tracing::warn!(
            error = %error.message(),
            "finished packages could not be removed"
        ),
    }
    Ok(())
}

/// How far along a package's members are, as far as removing the package is concerned.
///
/// The one predicate behind both ways a package leaves the queue: the timed removal below and
/// the manual "clear the list" in `package_handlers::clear_targets`. Both exist to avoid
/// throwing away something somebody is still waiting for, so both have to answer the question
/// the same way; a second copy of these rules is how the two drift apart.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PackageProgress {
    /// A member is resolving, downloading, verifying, repairing or extracting right now.
    Running,
    /// A member has not run yet: queued, waiting for a retry, or paused by hand.
    Waiting,
    /// A torrent member is still seeding. Its payload is in use even though it finished.
    Seeding,
    /// Every member settled, and every one of them succeeded.
    ///
    /// A skipped mirror counts as success: the file it stood in for came down another link.
    Finished,
    /// Every member settled, but at least one failed, was blocked or was cancelled.
    Unfinished,
}

impl PackageProgress {
    /// How strongly a single member's state speaks for the whole package. The highest one
    /// among the members wins: one running file outranks any number of finished ones.
    const fn rank(self) -> u8 {
        match self {
            Self::Finished => 0,
            Self::Unfinished => 1,
            Self::Waiting => 2,
            Self::Seeding => 3,
            Self::Running => 4,
        }
    }

    /// The stable error code that names why a package may not be cleared, if any.
    pub(crate) const fn blocking_code(self) -> Option<&'static str> {
        match self {
            Self::Running | Self::Waiting => Some("package.members_active"),
            Self::Seeding => Some("package.members_seeding"),
            Self::Finished | Self::Unfinished => None,
        }
    }
}

/// The verdict for one package, read from the states of its members.
///
/// A package with no members at all reports `Finished`: there is nothing left to wait for, and
/// the row is exactly the leftover both removal paths are meant to clean up.
pub(crate) fn package_progress(
    downloads: &[DownloadFile],
    package_id: PackageId,
) -> PackageProgress {
    downloads
        .iter()
        .filter(|file| file.package_id == package_id)
        .map(|file| match file.state {
            DownloadState::Resolving
            | DownloadState::Downloading
            | DownloadState::Verifying
            | DownloadState::Repairing
            | DownloadState::Extracting => PackageProgress::Running,
            DownloadState::Seeding => PackageProgress::Seeding,
            DownloadState::Queued | DownloadState::RetryWait | DownloadState::Paused => {
                PackageProgress::Waiting
            }
            DownloadState::Failed | DownloadState::Blocked | DownloadState::Cancelled => {
                PackageProgress::Unfinished
            }
            DownloadState::Completed | DownloadState::Skipped => PackageProgress::Finished,
        })
        // The loudest member decides, so the answer does not depend on the row order.
        .max_by_key(|progress| progress.rank())
        .unwrap_or(PackageProgress::Finished)
}

/// The packages that are due for removal.
///
/// Kept free of I/O so the rules are testable on their own: they are the whole feature, and
/// every one of them exists to avoid removing something somebody still wants.
fn due_packages(
    packages: &[DownloadPackage],
    downloads: &[DownloadFile],
    pending_extraction: &HashSet<PackageId>,
    settings: &SettingsResponse,
    now: Timestamp,
) -> Vec<PackageId> {
    let delay = SignedDuration::from_hours(i64::from(settings.auto_remove_delay_hours));
    packages
        .iter()
        .filter(|package| package.state == PackageState::Completed)
        // Not a failure to keep or not: its archives wait for the unpack program, and the list is
        // where somebody sees it and unpacks them (RD-1650-25).
        .filter(|package| !package.is_not_unpacked())
        .filter(|package| {
            // Without a delay there is nothing to measure, whatever the clock did since.
            package
                .completed_at
                .is_some_and(|finished| delay.is_zero() || finished + delay <= now)
        })
        // Post-processing still has the package in hand; its files are being written to.
        .filter(|package| !pending_extraction.contains(&package.id))
        .filter(|package| match package_progress(downloads, package.id) {
            // A package counts as finished only when every file did.
            PackageProgress::Finished => true,
            // Still working, still waiting, or still seeding: none of those is ours to remove.
            PackageProgress::Running | PackageProgress::Waiting | PackageProgress::Seeding => false,
            // Settled, but something did not succeed — a loose end worth looking at, unless
            // the operator said otherwise.
            PackageProgress::Unfinished => !settings.auto_remove_keep_failed,
        })
        .map(|package| package.id)
        .collect()
}

/// Shared with `package_clear`, which tests the same predicate from the manual side and would
/// otherwise need a second copy of these thirty fields.
#[cfg(test)]
#[path = "auto_remove_service/tests.rs"]
pub(crate) mod tests;
