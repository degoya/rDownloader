//! A container's update helper in the status (RD-1760-04): whether it would run an update, the
//! note this process left for it, and how the update it carries out stands.
//!
//! The note is remembered in memory only. The update replaces this process, and what the new one
//! shows comes from the helper's own file on the host.

use rd_core::Timestamp;
use rd_update::helper::{Helper, NOTE_VALID_FOR, PRESENT_FOR, Readiness, Run, RunState};

use super::UpdateService;
use super::install_state::OUTCOME_SHOWN_FOR;
use crate::dto::{UpdateHelperStatus, UpdateInstallStatus};

/// A note left for the helper.
#[derive(Clone, Debug)]
pub(super) struct Note {
    id: String,
    version: String,
    at: Timestamp,
}

impl UpdateService {
    /// The helper, when its folders are mounted.
    pub(super) fn helper(&self) -> Option<Helper> {
        self.0
            .installation
            .read()
            .ok()
            .and_then(|installation| installation.helper.clone())
            .filter(Helper::configured)
    }

    /// Whether the helper would carry out an update now; `None` without a helper.
    #[must_use]
    pub fn helper_readiness(&self) -> Option<Readiness> {
        self.helper()
            .map(|helper| helper.presence(Timestamp::now()).readiness)
    }

    pub(super) fn helper_status(&self) -> Option<UpdateHelperStatus> {
        let presence = self.helper()?.presence(Timestamp::now());
        Some(UpdateHelperStatus {
            state: presence.readiness.as_str().to_owned(),
            until: presence.until.map(Timestamp::to_rfc3339),
            seen_at: presence.seen.map(Timestamp::to_rfc3339),
        })
    }

    /// Leaves the note asking the helper for `version`.
    ///
    /// # Errors
    ///
    /// Without a helper, or when its folder cannot be written.
    pub fn ask_helper(&self, version: &str) -> anyhow::Result<()> {
        let helper = self
            .helper()
            .ok_or_else(|| anyhow::anyhow!("the update helper's folders are gone"))?;
        let note = Note {
            id: format!("{:032x}", rand::random::<u128>()),
            version: version.to_owned(),
            at: Timestamp::now(),
        };
        helper.ask(&note.id, &note.version, note.at)?;
        if let Ok(mut kept) = self.0.note.lock() {
            *kept = Some(note);
        }
        Ok(())
    }

    /// The update the helper was asked for: where it stands, or how it ended.
    pub(super) fn helper_run(&self) -> Option<UpdateInstallStatus> {
        let helper = self.helper()?;
        let now = Timestamp::now();
        let note = self.0.note.lock().ok().and_then(|note| note.clone());
        let run = helper.last_run();
        if let Some(note) = note
            && run.as_ref().is_none_or(|run| run.id != note.id)
        {
            let expired = now - note.at > NOTE_VALID_FOR;
            if expired && let Err(error) = helper.withdraw() {
                tracing::warn!(%error, "the note for the update helper could not be taken back");
            }
            return Some(UpdateInstallStatus {
                state: if expired { "failed" } else { "waiting" }.to_owned(),
                from_version: self.0.current.clone(),
                target_version: note.version,
                reason: expired.then(|| "update.helper_silent".to_owned()),
                started_at: note.at.to_rfc3339(),
                updated_at: now.to_rfc3339(),
            });
        }
        let run = run.filter(|run| self.still_says_something(run, now))?;
        let ended = matches!(
            run.state,
            RunState::Done | RunState::RolledBack | RunState::Failed
        );
        // The helper gives a sign of life every half minute while it works.
        let given_up = !ended
            && helper
                .presence(now)
                .seen
                .is_none_or(|seen| now - seen > PRESENT_FOR);
        let state = match run.state {
            _ if given_up => "failed",
            RunState::Waiting => "waiting",
            RunState::Running => "installing",
            RunState::RollingBack => "rolling_back",
            RunState::Done => "done",
            RunState::RolledBack => "rolled_back",
            RunState::Failed => "failed",
        };
        Some(UpdateInstallStatus {
            state: state.to_owned(),
            from_version: run.from,
            target_version: run.target,
            reason: if given_up {
                Some("update.helper_silent".to_owned())
            } else {
                run.reason.map(str::to_owned)
            },
            started_at: run.started.to_rfc3339(),
            updated_at: run.at.to_rfc3339(),
        })
    }

    /// As for the self-update: an ended one is history after a week, or once another version
    /// runs. One the helper could not read names no version and says nothing to anybody.
    fn still_says_something(&self, run: &Run, now: Timestamp) -> bool {
        if run.target.is_empty() {
            return false;
        }
        match run.state {
            RunState::Waiting | RunState::Running | RunState::RollingBack => true,
            RunState::Done => run.target == self.0.current && now - run.at <= OUTCOME_SHOWN_FOR,
            RunState::RolledBack | RunState::Failed => {
                (run.from == self.0.current || run.target == self.0.current)
                    && now - run.at <= OUTCOME_SHOWN_FOR
            }
        }
    }
}
