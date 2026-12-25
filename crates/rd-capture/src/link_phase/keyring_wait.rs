//! The wait for a keyring that is locked or not there yet (RD-1680-03).
//!
//! The looks for the token run on threads of their own: a read can stand behind a dialog for as
//! long as nobody answers it, and neither the agent's tasks nor its end may wait for that. One look
//! at a time: while a dialog is open there is no second one.

use std::time::Duration;

use anyhow::{Context, Result};
use tokio::sync::{Notify, oneshot};

use super::Surroundings;
use crate::{
    cli::RunArgs,
    config::{Ask, Found},
};

/// A look that has not answered yet.
type Answer = oneshot::Receiver<Result<Found>>;

/// What the first look came to in time.
pub(super) enum First {
    Found(Found),
    /// Nothing yet: probably a dialog nobody has answered.
    Unanswered(KeyringWait),
}

/// The wait, with the look it still has open.
#[derive(Default)]
pub(super) struct KeyringWait {
    open: Option<Answer>,
}

/// Looks for the token on a thread of its own, not one of the runtime's: the runtime would wait
/// for it when the agent ends.
fn look(around: &Surroundings, args: &RunArgs, ask: Ask) -> Answer {
    let (answer, answered) = oneshot::channel();
    let (connect, args) = (around.connect.clone(), args.clone());
    std::thread::spawn(move || {
        // Nobody listens any more once the agent ended or was linked anew.
        let _ = answer.send(connect(&args, ask));
    });
    answered
}

/// The look a phase starts with, which may ask the person.
pub(super) async fn first_look(around: &Surroundings, args: &RunArgs) -> Result<First> {
    let mut open = look(around, args, Ask::Person);
    match tokio::time::timeout(around.waits.answer, &mut open).await {
        Ok(answer) => Ok(First::Found(
            answer.context("the look for the token ended")??,
        )),
        Err(_) => Ok(First::Unanswered(KeyringWait { open: Some(open) })),
    }
}

/// Waits until the keyring says whether there is a token; for ever without a wait.
///
/// The agent looks again at a growing interval, without a dialog, and at once when `opened` says
/// that the person opened the link page, which may bring one.
pub(super) async fn until_answered(
    wait: Option<KeyringWait>,
    around: &Surroundings,
    args: &RunArgs,
    opened: &Notify,
) -> Result<Found> {
    let Some(mut wait) = wait else {
        return std::future::pending().await;
    };
    let mut interval = around.waits.first;
    loop {
        if let Some(open) = wait.open.take() {
            match open.await.context("the look for the token ended")?? {
                Found::KeyringClosed => {}
                found => return Ok(found),
            }
        }
        let ask = tokio::select! {
            () = opened.notified() => {
                interval = around.waits.first;
                Ask::Person
            }
            () = tokio::time::sleep(interval) => {
                interval = next_interval(interval, around.waits.longest);
                Ask::Quietly
            }
        };
        wait.open = Some(look(around, args, ask));
    }
}

/// Twice as long as the last, never longer than `longest`.
fn next_interval(last: Duration, longest: Duration) -> Duration {
    last.saturating_mul(2).min(longest)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::next_interval;
    use crate::link_phase::WAITS;

    #[test]
    fn the_interval_grows_to_its_bound() {
        let mut interval = WAITS.first;
        let mut seen = vec![interval.as_secs()];
        for _ in 0..5 {
            interval = next_interval(interval, WAITS.longest);
            seen.push(interval.as_secs());
        }
        assert_eq!(seen, [5, 10, 20, 40, 60, 60]);
        assert_eq!(WAITS.longest, Duration::from_secs(60));
    }
}
