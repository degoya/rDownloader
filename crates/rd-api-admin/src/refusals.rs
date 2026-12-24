//! What the automatic install and the automatic restart remember of a refusal at their start
//! (RD-1650-21): what was refused is left alone for [`RETRY_AFTER_REFUSAL`], and each reason is
//! recorded once. Memory only, so a start of the service records it once more.

use std::collections::HashSet;

use rd_core::{SignedDuration, Timestamp};

/// How long what was refused at its start is left alone.
const RETRY_AFTER_REFUSAL: SignedDuration = SignedDuration::from_hours(1);

/// The refusals of one loop, by what was refused: a version, or the restart.
#[derive(Debug, Default)]
pub(crate) struct Refusals {
    /// What was last refused, and when it may be tried again.
    waiting: Option<(String, Timestamp)>,
    /// Every subject and code recorded.
    recorded: HashSet<(String, String)>,
}

impl Refusals {
    /// Whether `subject` was refused less than an hour before `now`.
    pub(crate) fn holds(&self, subject: &str, now: Timestamp) -> bool {
        self.waiting
            .as_ref()
            .is_some_and(|(refused, until)| refused == subject && now < *until)
    }

    /// Whether `subject` was refused before, for whatever reason.
    pub(crate) fn seen(&self, subject: &str) -> bool {
        self.recorded.iter().any(|(refused, _)| refused == subject)
    }

    /// Remembers that `subject` was refused with `code`; whether that is to be recorded, which
    /// it is once. `passing` is a refusal that is no failure, such as a download that started in
    /// between: the next quiet moment tries again.
    pub(crate) fn refused(
        &mut self,
        subject: &str,
        code: &str,
        passing: bool,
        now: Timestamp,
    ) -> bool {
        if !passing {
            self.waiting = Some((subject.to_owned(), now + RETRY_AFTER_REFUSAL));
        }
        self.recorded.insert((subject.to_owned(), code.to_owned()))
    }
}
