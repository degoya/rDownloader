//! The question a server action asks while downloads run, and which click answers it
//! (RD-1680-10). The service refuses the first one, a notification asks to choose the entry again,
//! and only a click made after that notification was there is the answer. "Install server update"
//! and "Restart server" each hold their own [`Question`], so neither answers the other's.

use std::time::Duration;

use tokio::time::Instant;

use super::CONFIRM_WINDOW;

/// How long the question must have been there before a click answers it. It takes about a second to
/// see a notification, and the slowest double click Windows can be set to is 900 ms.
pub(super) const READ_TIME: Duration = Duration::from_secs(1);

/// What a click means to the question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Answer {
    /// No question is open: the click asks the service.
    Asks,
    /// The click answers the question: it is carried out while downloads run.
    Confirms,
    /// Made before the question could be read: dropped, and the question stays open.
    TooSoon,
}

/// One action's question; closed until the service refused it for running downloads.
#[derive(Debug, Default)]
pub(super) struct Question {
    /// When the desktop had the notification that asks.
    shown_at: Option<Instant>,
}

impl Question {
    pub(super) fn open(&mut self, shown_at: Instant) {
        self.shown_at = Some(shown_at);
    }

    pub(super) fn close(&mut self) {
        self.shown_at = None;
    }

    /// Judged by the moment of the click, not by when the watch comes to it.
    pub(super) fn answer(&self, clicked_at: Instant) -> Answer {
        let Some(shown_at) = self.shown_at else {
            return Answer::Asks;
        };
        // Zero for a click before the question.
        let after = clicked_at.saturating_duration_since(shown_at);
        if after < READ_TIME {
            Answer::TooSoon
        } else if after < CONFIRM_WINDOW {
            Answer::Confirms
        } else {
            Answer::Asks
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::Instant;

    use super::{Answer, CONFIRM_WINDOW, Question, READ_TIME};

    /// Only a click from [`READ_TIME`] after the question to the end of the window answers it, and
    /// one that came too soon leaves it open.
    #[test]
    fn only_a_click_after_the_question_answers_it() {
        let shown_at = Instant::now() + Duration::from_secs(60);
        let moment = Duration::from_millis(1);
        let mut question = Question::default();
        assert_eq!(question.answer(shown_at), Answer::Asks);
        question.open(shown_at);
        for (clicked_at, answer) in [
            (shown_at - Duration::from_secs(1), Answer::TooSoon),
            (shown_at, Answer::TooSoon),
            (shown_at + READ_TIME - moment, Answer::TooSoon),
            (shown_at + READ_TIME, Answer::Confirms),
            (shown_at + CONFIRM_WINDOW - moment, Answer::Confirms),
            (shown_at + CONFIRM_WINDOW, Answer::Asks),
        ] {
            assert_eq!(question.answer(clicked_at), answer);
        }
        question.close();
        assert_eq!(question.answer(shown_at + READ_TIME), Answer::Asks);
    }
}
