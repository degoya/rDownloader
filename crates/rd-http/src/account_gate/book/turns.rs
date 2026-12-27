//! Whose turn it is: which waiting request may open the next connection, and whether one that
//! finished its chunk keeps its seat.

use std::{collections::HashSet, time::Instant};

use rd_core::DownloadId;

use super::{ANSWER_SOON, Book};

impl Book {
    /// How many requests may be unanswered at once. An account opens its connections in steps,
    /// so that a limit nobody knows yet refuses a few of them and not a hundred; as many as ran
    /// before need no steps.
    fn unanswered_at_most(&self) -> usize {
        if self.careful {
            return 1;
        }
        let open = self.open_total();
        (open / 2).max(4).max(self.proven.saturating_sub(open))
    }

    /// The waiter whose turn it is, and whether it goes beyond the limit; `None` while nobody
    /// may ask.
    pub(in crate::account_gate) fn next(&self, now: Instant) -> Option<(u64, bool)> {
        if self.cooling(now).is_some() {
            return None;
        }
        let unanswered = self
            .asking
            .values()
            .filter(|asking| {
                self.careful || now.saturating_duration_since(asking.since) < ANSWER_SOON
            })
            .count();
        if unanswered >= self.unanswered_at_most() {
            return None;
        }
        let taken = self.taken(now);
        let ready = || {
            self.waiters
                .iter()
                .filter(|waiter| !waiter.host_busy && self.may_ask(waiter.download, now))
        };
        // A file's first connection comes before any further one of another file.
        let firsts = ready()
            .filter(|waiter| self.of_file(waiter.download) == 0)
            .collect::<Vec<_>>();
        if let Some(first) = firsts.iter().min_by_key(|waiter| waiter.since) {
            let Some(limit) = self.limit else {
                return Some((first.ticket, false));
            };
            // Its own reserved seat is among the taken ones.
            if let Some(kept) = firsts
                .iter()
                .filter(|waiter| self.keeps_seat(waiter.download))
                .min_by_key(|waiter| waiter.since)
                && taken <= limit.value
            {
                return Some((kept.ticket, false));
            }
            if taken < limit.value || self.may_find_out(limit, first.download, now) {
                return Some((first.ticket, false));
            }
        }
        let runs = || {
            ready()
                .filter(|waiter| self.of_file(waiter.download) > 0)
                .min_by_key(|waiter| (self.of_file(waiter.download), waiter.since))
        };
        let further = runs().filter(|waiter| {
            self.per_file
                .is_none_or(|most| self.of_file(waiter.download) < most)
        });
        let Some(limit) = self.limit else {
            // Every file has what one file may have: now and then one of them tries one more.
            let one_more = || {
                (self.asking.is_empty() && self.raise_due(now))
                    .then(runs)
                    .flatten()
            };
            return further
                .map(|further| (further.ticket, false))
                .or_else(|| one_more().map(|waiter| (waiter.ticket, true)));
        };
        if firsts.is_empty()
            && taken + self.wishes(now) < limit.value
            && let Some(further) = further
        {
            return Some((further.ticket, false));
        }
        // A file nobody ever served was refused: one that runs finds out whether that was the
        // account's word.
        if (self.doubts() || self.crowded > 0)
            && let Some(further) = further
            && self.may_find_out(limit, further.download, now)
        {
            return Some((further.ticket, false));
        }
        // One more than the limit, now and then, with a file that has its link: best one that
        // runs, for which a refusal changes nothing.
        let further = further.or_else(|| firsts.first().copied())?;
        (self.all_run(limit, now) && self.raise_due(now)).then_some((further.ticket, true))
    }

    /// Whether a connection of `download` that finished its chunk goes on with the next one. A
    /// file keeps its last connection; any other goes to a file that has none.
    pub(in crate::account_gate) fn goes_on(&self, download: DownloadId, now: Instant) -> bool {
        let Some(limit) = self.limit else {
            return true;
        };
        if self.open.get(&download).copied().unwrap_or(0) <= 1 {
            return true;
        }
        // A seat that only settles is free soon, and closing one more would settle as well.
        let wanted = self.wishes(now) + self.files_without(now);
        wanted == 0
            || self.open_total() + self.asking.len() + self.reserved() + wanted <= limit.value
    }

    /// Every connection the account may have is taken, or will be by the requests that wait.
    pub(in crate::account_gate) fn is_full(&self, now: Instant) -> bool {
        self.limit
            .is_some_and(|limit| self.taken(now) + self.waiting() >= limit.value)
    }

    /// Running files that wait for a connection, have none and no seat kept: a further file does
    /// not start before them.
    pub(super) fn files_without(&self, now: Instant) -> usize {
        self.waiters
            .iter()
            .map(|waiter| waiter.download)
            .filter(|file| {
                self.of_file(*file) == 0 && !self.keeps_seat(*file) && self.may_ask(*file, now)
            })
            .collect::<HashSet<_>>()
            .len()
    }

    /// Wishes stand in no order among themselves: the queue is walked in its own, so whoever is
    /// asked for first and has a wish takes the seat. A file without one stands behind them.
    pub(super) fn wishes_before(&self, download: DownloadId) -> usize {
        if self.wishes.contains_key(&download) {
            0
        } else {
            self.wishes.len()
        }
    }
}
