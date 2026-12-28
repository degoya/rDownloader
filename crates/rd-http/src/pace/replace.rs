//! Replacing one slow connection by a new one, once, and what is learned from it (RD-1710-03).
//!
//! The rules, each against a harm: one replacement at a time for a hoster, the old connection
//! closed first and some seconds waited, so the server never counts one more than before. The same
//! address, from the recorded offset, so no new link and nothing twice. One in ten minutes for a
//! file. No faster: an hour of rest for the hoster. Slow again after a similar amount: the hoster
//! means it, and it is left alone. Refused: left alone for a month, across restarts.

use std::{
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use rd_core::{SignedDuration, Timestamp};
use tokio::sync::{Mutex, OwnedMutexGuard};

use super::{
    Book, FilePace, Meter, PaceEventKind, PaceHoster, PaceRules, SlowReason, StreamPace,
    line::Replaces,
    rules::{SLOW_BELOW, WORTH_IT},
};

/// How long a hoster is left alone that did not continue a file on a new connection.
const REFUSED_FOR: SignedDuration = SignedDuration::from_hours(30 * 24);
/// How long a replacement may take until the new connection is there, and until it is judged.
/// A file paused or ended meanwhile leaves no verdict.
///
/// The first is longer than both waits and both times a server may take to answer, or the
/// verdict of the last try would find nobody waiting for it.
const OPENS_WITHIN: Duration = Duration::from_secs(6 * 60);
const JUDGED_WITHIN: Duration = Duration::from_secs(12 * 60);

/// What is known of one hoster's connections.
#[derive(Debug, Default)]
pub(super) struct Hoster {
    attempt: Option<Attempt>,
    rests_until: Option<Instant>,
    /// Its connections become slow after a similar amount each time.
    means_it: bool,
    pub(super) refused_until: Option<Timestamp>,
}

/// A replacement under way.
#[derive(Debug)]
struct Attempt {
    began: Instant,
    old: u32,
    new: Option<u32>,
    /// What the new connection has to reach.
    enough: f64,
    fast_until: u64,
    /// The requests of the old connection open the new one after each other: how many rounds one
    /// of them was turned away in.
    turn: Arc<Mutex<usize>>,
}

impl Hoster {
    /// Whether a connection of it may be replaced now.
    fn is_open(&self, now: Instant, at: Timestamp) -> bool {
        self.attempt.is_none()
            && !self.means_it
            && self.rests_until.is_none_or(|until| until <= now)
            && self.refused_until.is_none_or(|until| until <= at)
    }
}

/// One request's side of a replacement.
#[derive(Debug)]
pub(crate) struct Replacement {
    file: FilePace,
    /// The connection's hoster: another file may have opened it.
    hoster: Arc<PaceHoster>,
    old: u32,
    pub(crate) began: Instant,
    turn: Arc<Mutex<usize>>,
}

impl Replacement {
    /// `None` where the attempt was given up meanwhile; `meter` is then no longer asked.
    pub(super) fn of(file: &FilePace, line: u32, meter: &Meter) -> Option<Self> {
        file.book.with(|book| {
            let of_line = book.lines.get(&line).and_then(|held| {
                let attempt = book.hosters.get(&held.hoster.key)?.attempt.as_ref()?;
                (attempt.old == line).then_some((&held.hoster, attempt))
            });
            let Some((hoster, attempt)) = of_line else {
                meter.ask_no_more();
                return None;
            };
            Some(Self {
                file: file.clone(),
                hoster: Arc::clone(hoster),
                old: line,
                began: attempt.began,
                turn: Arc::clone(&attempt.turn),
            })
        })
    }

    /// The waits before each try to open the new connection.
    pub(crate) const fn waits(&self) -> [Duration; 2] {
        self.file.book.rules.waits
    }

    /// This request's turn to open the new connection.
    pub(crate) async fn turn(&self) -> OwnedMutexGuard<usize> {
        Arc::clone(&self.turn).lock_owned().await
    }

    /// `stream` is the answer on the new connection.
    pub(crate) fn opened(&self, stream: &StreamPace) {
        let Some((_, number)) = &stream.line else {
            return;
        };
        if *number == self.old {
            // No new client was to be had, and the old one went on over its own connection.
            self.failed();
            return;
        }
        self.file.book.with(|book| {
            let hoster = book.hosters.get_mut(&self.hoster.key);
            let attempt = hoster.and_then(|hoster| hoster.attempt.as_mut());
            let Some(attempt) = attempt.filter(|attempt| attempt.old == self.old) else {
                return;
            };
            if attempt.new.is_some() {
                return;
            }
            attempt.new = Some(*number);
            let replaces = Replaces {
                line: self.old,
                fast_until: attempt.fast_until,
            };
            if let Some(line) = book.lines.get_mut(number) {
                line.replaces = Some(replaces);
            }
        });
    }

    /// The server did not continue the file on a new connection.
    pub(crate) fn refused(&self) {
        let until = Timestamp::now().saturating_add(REFUSED_FOR);
        self.end(PaceEventKind::ReplacementRefused, |hoster| {
            hoster.refused_until = Some(until);
        });
        self.file.book.with(|book| {
            book.refused = true;
            book.changed = true;
        });
    }

    /// No new connection was to be had, for want of a place or of the network. The link is as
    /// good as before.
    pub(crate) fn failed(&self) {
        self.file.link_holds.store(true, Ordering::Release);
        let until = Instant::now() + self.file.book.rules.rest;
        self.end(PaceEventKind::ReplacementDidNotHelp, |hoster| {
            hoster.rests_until = Some(until);
        });
    }

    fn end(&self, event: PaceEventKind, learn: impl FnOnce(&mut Hoster)) {
        self.file.book.with(|book| {
            let Some(hoster) = book.hosters.get_mut(&self.hoster.key) else {
                return;
            };
            // Another request of the same connection may have ended it already.
            if hoster
                .attempt
                .take_if(|held| held.old == self.old)
                .is_none()
            {
                return;
            }
            learn(hoster);
            let file = book.files.get(&self.file.id).map(|file| file.number);
            book.history
                .event(Timestamp::now(), event, file, Some(self.old));
        });
    }
}

impl Book {
    /// Judges the replacements under way and begins new ones.
    pub(super) fn replace(
        &mut self,
        now: Instant,
        at: Timestamp,
        replaces: bool,
        rules: &PaceRules,
    ) {
        self.judge_replacements(now, at, rules);
        // Nothing is known of one that is open but that it is.
        self.hosters.retain(|_, hoster| !hoster.is_open(now, at));
        let mut slow: Vec<u32> = self
            .lines
            .values()
            .filter(|line| line.reason == Some(SlowReason::Hoster))
            .map(|line| line.number)
            .collect();
        slow.sort_unstable();
        for number in slow {
            let Some(line) = self.lines.get(&number) else {
                continue;
            };
            let hoster = self.hosters.entry(line.hoster.key.clone()).or_default();
            if hoster.is_open(now, at)
                && let Some(before) = line.replaces
                && similar(before.fast_until, line.fast_until)
            {
                hoster.means_it = true;
                let event = PaceEventKind::HosterLimitAccepted;
                self.history.event(at, event, None, Some(number));
            }
            if !replaces || !line.is_replaceable() || !hoster.is_open(now, at) {
                continue;
            }
            let downloads = line.downloads();
            let too_soon = downloads.iter().any(|id| {
                let file = self.files.get(id);
                file.and_then(|file| file.replaced)
                    .is_some_and(|last| now.saturating_duration_since(last) < rules.per_file)
            });
            if too_soon {
                continue;
            }
            hoster.attempt = Some(Attempt {
                began: now,
                old: number,
                new: None,
                // Several times what it was, and no longer slow by the measure of the old one: a
                // connection that sent nothing at all is outdone by anything.
                enough: (line.slow_rate(rules) * WORTH_IT).max(line.held.rate * SLOW_BELOW),
                fast_until: line.fast_until,
                turn: Arc::default(),
            });
            line.ask();
            tracing::info!(
                hoster = %line.hoster.name,
                connection = number,
                held = line.held.rate as u64,
                now = line.slow_rate(rules) as u64,
                "a connection became slow; it is replaced once"
            );
            let event = PaceEventKind::ConnectionReplaced;
            for id in downloads {
                if let Some(file) = self.files.get_mut(&id) {
                    file.replaced = Some(now);
                    self.history
                        .event(at, event, Some(file.number), Some(number));
                }
            }
        }
    }

    fn judge_replacements(&mut self, now: Instant, at: Timestamp, rules: &PaceRules) {
        let lines = &self.lines;
        let history = &mut self.history;
        for hoster in self.hosters.values_mut() {
            let Some(attempt) = &hoster.attempt else {
                continue;
            };
            let runs = now.saturating_duration_since(attempt.began);
            let Some(new) = attempt.new else {
                if runs > OPENS_WITHIN {
                    hoster.attempt = None;
                }
                continue;
            };
            let Some(line) = lines.get(&new).filter(|line| line.is_busy()) else {
                hoster.attempt = None;
                continue;
            };
            if line.held.rate >= attempt.enough {
                history.event(at, PaceEventKind::ReplacementHelped, None, Some(new));
                hoster.attempt = None;
            } else if line.has_run(rules.held_over * 3) {
                let event = PaceEventKind::ReplacementDidNotHelp;
                history.event(at, event, None, Some(new));
                hoster.rests_until = Some(now + rules.rest);
                hoster.attempt = None;
            } else if runs > JUDGED_WITHIN {
                hoster.attempt = None;
            }
        }
    }
}

/// Whether two connections carried a similar amount before they became slow.
fn similar(one: u64, other: u64) -> bool {
    let (less, more) = (one.min(other), one.max(other));
    more <= less.saturating_mul(2)
}
