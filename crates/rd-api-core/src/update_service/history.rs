//! The updates so far in the status (RD-1790-02). `rd_update::history` says what is kept; this
//! writes it down at the start, every [`super::TICK`] and whenever the status is read, so the end of
//! a helper's run is known before the next one takes its place.

use rd_core::Timestamp;
use rd_update::{
    InstallKind,
    history::{Ended, History},
    install::Journal,
};

use super::UpdateService;
use crate::dto::UpdateHistoryEntry;

impl UpdateService {
    /// Brings the history up to date and returns it, the newest update first. One that cannot be
    /// written is logged; the update itself does not depend on it.
    pub(super) fn history(&self) -> Vec<UpdateHistoryEntry> {
        let data = self.data_dir();
        let ended = if self.install_kind() == InstallKind::Docker {
            self.helper()
                .and_then(|helper| helper.last_run())
                .and_then(|run| Ended::of_helper(&run))
        } else {
            Journal::read(&data)
                .ok()
                .flatten()
                .and_then(|journal| Ended::of_journal(&journal))
        };
        // One at a time: two readers of the status would write over each other.
        let _one = self
            .0
            .history
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = History::read(&data);
        let mut history = before.clone();
        history.record(&self.0.current, Timestamp::now(), ended);
        if history != before
            && let Err(error) = history.write(&data)
        {
            tracing::warn!(%error, "the history of the updates could not be written");
        }
        history
            .newest_first()
            .map(|entry| UpdateHistoryEntry {
                at: entry.at.to_rfc3339(),
                from_version: entry.from.clone(),
                to_version: entry.to.clone(),
                outcome: entry.outcome.as_str().to_owned(),
                reason: entry.reason.clone(),
            })
            .collect()
    }
}
