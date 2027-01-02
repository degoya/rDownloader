//! Which versions ran here and how each update ended (RD-1790-02), for the Updates page.
//!
//! Two things are written down. **A version that changed** between two starts, whoever changed it:
//! a package manager, a script of the person's own, the update button. And **how an update ended**
//! that this program or the container's helper carried out, with the stable code of why. The second
//! knows more than the first, so it takes the place of the starts it caused: a new version that ran
//! for a minute and was taken back is one line, not two.
//!
//! It lies beside the update journal (`<data>/update/history.json`) and not in the database: putting
//! back the copy from before an update would forget the very update it was needed for. It holds
//! versions, times and words of a fixed list, never what a script printed, and nothing here
//! starts anything.

use std::path::Path;

use rd_core::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use crate::helper::{Run, RunState};
use crate::install::{Journal, Phase, update_dir, write_atomically};

/// Inside `install::UPDATE_DIR`.
const FILE: &str = "history.json";
/// How many updates are kept.
pub const KEPT: usize = 20;
/// The old version can start a moment after the update that brought it back is written down.
const START_AFTER_END: SignedDuration = SignedDuration::from_mins(5);

/// How an update ended.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Done,
    /// The new version did not prove itself and the old one is back.
    RolledBack,
    Failed,
    /// Somebody started an older version than before.
    OlderVersion,
}

impl Outcome {
    /// The stable word for the interface.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::RolledBack => "rolled_back",
            Self::Failed => "failed",
            Self::OlderVersion => "older_version",
        }
    }
}

/// One update.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Entry {
    pub at: Timestamp,
    pub from: String,
    pub to: String,
    pub outcome: Outcome,
    /// The stable code of why it failed or was taken back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Which update this is the end of; empty for a version that was found changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<String>,
}

/// An update that has ended, as the helper or the journal tells it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Ended {
    started: Timestamp,
    entry: Entry,
}

/// The updates of one data directory, the oldest first.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct History {
    /// The version the last start ran.
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    entries: Vec<Entry>,
}

impl Ended {
    /// The end of a run of the container's helper; `None` while it runs, or for one that names no
    /// versions.
    #[must_use]
    pub fn of_helper(run: &Run) -> Option<Self> {
        let outcome = match run.state {
            RunState::Done => Outcome::Done,
            RunState::RolledBack => Outcome::RolledBack,
            RunState::Failed => Outcome::Failed,
            RunState::Waiting | RunState::Running | RunState::RollingBack => return None,
        };
        Self::new(
            outcome,
            (&run.from, &run.target),
            (run.started, run.at),
            run.reason,
            &run.id,
        )
    }

    /// The end of an update this installation carried out itself.
    #[must_use]
    pub fn of_journal(journal: &Journal) -> Option<Self> {
        let outcome = match journal.phase {
            Phase::Verified => Outcome::Done,
            Phase::RolledBack => Outcome::RolledBack,
            Phase::Failed => Outcome::Failed,
            _ => return None,
        };
        Self::new(
            outcome,
            (&journal.plan.from_version, &journal.plan.target_version),
            (journal.started_at, journal.updated_at),
            journal.reason.as_deref(),
            &journal.started_at.to_rfc3339(),
        )
    }

    fn new(
        outcome: Outcome,
        (from, to): (&str, &str),
        (started, at): (Timestamp, Timestamp),
        reason: Option<&str>,
        update: &str,
    ) -> Option<Self> {
        let known = |version: &str| crate::parse_version(version).is_some();
        if !known(from) || !known(to) || update.is_empty() {
            return None;
        }
        Some(Self {
            started,
            entry: Entry {
                at,
                from: from.to_owned(),
                to: to.to_owned(),
                outcome,
                reason: reason
                    .filter(|code| outcome != Outcome::Done && is_code(code))
                    .map(str::to_owned),
                update: Some(update.to_owned()),
            },
        })
    }
}

impl History {
    /// The history of `data`; an empty one when there is none or it cannot be read, which is
    /// logged. Nothing depends on it.
    #[must_use]
    pub fn read(data: &Path) -> Self {
        let path = update_dir(data).join(FILE);
        let text = match std::fs::read(&path) {
            Ok(text) => text,
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(%error, "the history of the updates could not be read");
                }
                return Self::default();
            }
        };
        serde_json::from_slice(&text).unwrap_or_else(|error| {
            tracing::warn!(%error, "the history of the updates is damaged and starts anew");
            Self::default()
        })
    }

    /// Writes down that `version` runs, and how the last update ended.
    pub fn record(&mut self, version: &str, now: Timestamp, ended: Option<Ended>) {
        let before = self.version.replace(version.to_owned());
        if let Some(from) = before.filter(|from| from != version) {
            let outcome = if crate::is_newer(version, &from) {
                Outcome::Done
            } else {
                Outcome::OlderVersion
            };
            self.entries.push(Entry {
                at: now,
                from,
                to: version.to_owned(),
                outcome,
                reason: None,
                update: None,
            });
        }
        if let Some(ended) = ended {
            self.end(ended);
        }
        self.entries.sort_by_key(|entry| entry.at);
        let surplus = self.entries.len().saturating_sub(KEPT);
        self.entries.drain(..surplus);
    }

    /// Puts the end of an update in the place of what was known of it: its own earlier line, for
    /// one that proved itself late, and the starts it caused.
    fn end(&mut self, Ended { started, entry }: Ended) {
        // One older than everything kept fell out before, and does not come back.
        if self.entries.len() >= KEPT && self.entries.iter().all(|kept| kept.at > entry.at) {
            return;
        }
        let versions = [&entry.from, &entry.to];
        self.entries.retain(|kept| {
            let caused = kept.update.is_none()
                && kept.at >= started
                && kept.at <= entry.at + START_AFTER_END
                && versions.contains(&&kept.from)
                && versions.contains(&&kept.to);
            kept.update != entry.update && !caused
        });
        self.entries.push(entry);
    }

    /// Writes the history to `data`.
    ///
    /// # Errors
    ///
    /// When the folder or the file cannot be written.
    pub fn write(&self, data: &Path) -> anyhow::Result<()> {
        let directory = update_dir(data);
        std::fs::create_dir_all(&directory)?;
        write_atomically(&directory.join(FILE), &serde_json::to_vec_pretty(self)?)
    }

    /// The updates, the newest first.
    pub fn newest_first(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().rev()
    }
}

/// Whether `reason` is one of this program's own codes, and no text from anywhere else.
fn is_code(reason: &str) -> bool {
    reason.len() <= 64
        && reason.strip_prefix("update.").is_some_and(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
        })
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
