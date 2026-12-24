//! How a start shows the updater that it is getting on, and how long the updater waits for it
//! (RD-1650-26).
//!
//! A new version brings the database up to date before it answers its health route, which takes
//! minutes for a large one, and a start that hangs is silent just as long. So the version that
//! starts reports to `<data>/update/start-progress` ([`StartReport`]) while an updater waits for
//! it: at every step of its start, and from within the database's work. The updater
//! ([`StartWatch`]) takes a report that changed for progress. A start that reports nothing for as
//! long as the plan allows (`health_timeout_secs`) is given up, and so is one that has not
//! answered after [`LONGEST_START`], whatever it reports.
//!
//! Either half works with a version that lacks the other: a start nobody waits for reports
//! nothing, and an updater that hears nothing waits as long as it always did.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::{update_dir, updater_running};

/// Inside `<data>/update`: the process that starts and how often it has reported.
pub(crate) const PROGRESS_FILE: &str = "start-progress";

/// How long the updater waits at the most for a start that keeps reporting progress. Several
/// times what a large database needs, and short enough that the stop before it and the way back
/// after it still end within the half hour the capture agent follows an update for.
pub const LONGEST_START: Duration = Duration::from_mins(20);

/// The least time between two reports: the database's work asks for far more of them.
const REPORT_INTERVAL: Duration = Duration::from_secs(1);

/// What a start tells the updater that waits for it.
#[derive(Debug)]
pub struct StartReport {
    path: PathBuf,
    /// How often it reported, and when it last did.
    reported: Mutex<(u64, Option<Instant>)>,
}

impl StartReport {
    /// The report of the start on `data`; `None` when no updater waits for one.
    #[must_use]
    pub fn begin(data: &Path) -> Option<Self> {
        updater_running(data).then(|| Self {
            path: update_dir(data).join(PROGRESS_FILE),
            reported: Mutex::new((0, None)),
        })
    }

    /// Something got done. Written at most once a second; a report that cannot be written costs
    /// the start nothing but the longer wait.
    pub fn step(&self) {
        let mut reported = self.reported.lock().unwrap_or_else(PoisonError::into_inner);
        if reported
            .1
            .is_some_and(|last| last.elapsed() < REPORT_INTERVAL)
        {
            return;
        }
        *reported = (reported.0 + 1, Some(Instant::now()));
        let text = format!("{} {}\n", std::process::id(), reported.0);
        if let Err(error) = fs::write(&self.path, text) {
            tracing::debug!(%error, "the start's progress could not be reported");
        }
    }
}

/// The updater's patience with one start.
#[derive(Debug)]
pub struct StartWatch {
    path: PathBuf,
    /// How long a start may report nothing.
    silence: Duration,
    seen: Option<Vec<u8>>,
    /// When the report last changed, from the start of the watch.
    heard: Duration,
}

impl StartWatch {
    /// Watches the start on `data`, which may stay silent for `silence`.
    #[must_use]
    pub fn begin(data: &Path, silence: Duration) -> Self {
        let path = update_dir(data).join(PROGRESS_FILE);
        Self {
            seen: fs::read(&path).ok(),
            path,
            silence,
            heard: Duration::ZERO,
        }
    }

    /// Reads the report `elapsed` after the start: why the start is given up, or `None` while it
    /// is worth waiting for.
    pub fn given_up(&mut self, elapsed: Duration) -> Option<String> {
        let report = fs::read(&self.path).ok();
        if report != self.seen {
            self.seen = report;
            self.heard = elapsed;
        }
        if elapsed >= LONGEST_START.max(self.silence) {
            return Some(format!(
                "did not answer within {} seconds",
                LONGEST_START.max(self.silence).as_secs()
            ));
        }
        (elapsed.saturating_sub(self.heard) >= self.silence).then(|| {
            format!(
                "did not answer and reported no progress for {} seconds",
                self.silence.as_secs()
            )
        })
    }
}

#[cfg(test)]
#[path = "progress_tests.rs"]
mod tests;
