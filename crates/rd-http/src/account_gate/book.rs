//! What is known of one account's connections, and who may open the next one: plain state with
//! the time handed in, so every rule is tested without a clock or a server.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::{Duration, Instant},
};

use rd_core::DownloadId;

mod doubt;
mod learning;
mod turns;

use doubt::{Doubt, Refused};

/// How long nothing further is asked of an account after a refusal; doubled while no request
/// gets through, up to [`COOLDOWN_AT_MOST`].
pub(super) const COOLDOWN: Duration = Duration::from_secs(5);
const COOLDOWN_AT_MOST: Duration = Duration::from_secs(60);
/// How long after a connection ended the hoster may still count it.
pub(super) const RECENTLY: Duration = Duration::from_secs(10);
/// How long an ended connection keeps its seat at least where the limit is known: the hoster
/// notices the end later than this side does. Doubled up to the longest time while refusals
/// suggest that it still counts connections that ended.
pub(super) const SETTLE_LEAST: Duration = Duration::from_millis(500);
const SETTLE_AT_MOST: Duration = Duration::from_secs(8);
/// How soon a longer time is halved again; doubled whenever it proves too short.
const SETTLE_REVIEW: Duration = Duration::from_secs(30);
/// How soon one connection more than a new limit is tried; doubled with every refusal, so a
/// right limit costs a handful of single refusals in the first minutes and then one an hour.
pub(super) const RAISE: Duration = Duration::from_secs(30);
const RAISE_AT_MOST: Duration = Duration::from_secs(60 * 60);
/// How soon the next one is tried after one more got through.
const RAISE_AGAIN: Duration = Duration::from_secs(5);
/// An unanswered request older than this no longer holds the next ones back: a server may take
/// its time before it answers.
const ANSWER_SOON: Duration = Duration::from_secs(2);
/// How long a queued file's wish for a seat stands without being repeated.
const WISH: Duration = Duration::from_secs(4);
/// What was learned is forgotten when the account was idle and not refused for this long.
pub(super) const REMEMBERED: Duration = Duration::from_secs(60 * 60);

/// The connections the account was full at.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Limit {
    pub(super) value: usize,
    /// Whether the first connection of a file was refused. A further connection of a file that
    /// has some may also be refused by a limit of that file.
    pub(super) confirmed: bool,
}

/// A request sent and not answered yet.
#[derive(Clone, Copy, Debug)]
struct Asking {
    download: DownloadId,
    first: bool,
    beyond: bool,
    since: Instant,
}

/// A file whose attempt runs.
#[derive(Clone, Copy, Debug)]
struct Start {
    /// Tells this attempt from the one before it, whose end may be noticed later.
    attempt: u64,
    /// The file has had a connection in this attempt, or needs none.
    opened: bool,
    /// Started beyond the limit, to find out whether the account may have one more.
    beyond: bool,
    /// Holds a seat for the file until it asks for it.
    reserved: bool,
    since: Instant,
    /// The engine has reported this attempt's refusal already.
    told: bool,
}

#[derive(Clone, Copy, Debug)]
struct Waiter {
    ticket: u64,
    download: DownloadId,
    since: Instant,
    /// Waits for its host, not for the account.
    host_busy: bool,
}

#[derive(Debug, Default)]
pub(super) struct Book {
    pub(super) limit: Option<Limit>,
    /// Connections one file may have, where the hoster limits those and not the account's.
    pub(super) per_file: Option<usize>,
    /// The file's and the account's connections when a further one of a file was refused last.
    last_further: Option<(usize, usize)>,
    /// The most connections one file had at once.
    most_of_file: usize,
    /// The most connections that ran at once.
    pub(super) proven: usize,
    open: HashMap<DownloadId, usize>,
    asking: HashMap<u64, Asking>,
    starting: HashMap<DownloadId, Start>,
    attempts: u64,
    waiters: Vec<Waiter>,
    wishes: HashMap<DownloadId, Instant>,
    /// When connections ended, for as long as [`RECENTLY`].
    ended: VecDeque<Instant>,
    /// How much longer than [`SETTLE_LEAST`] an ended connection keeps its seat.
    settle: Duration,
    settle_review: Option<Instant>,
    settle_step: Duration,
    cooldown: Duration,
    cool_until: Option<Instant>,
    /// Nothing got through since the last refusal.
    refused_last: bool,
    /// Nothing got through since the last pause: one request at a time.
    careful: bool,
    last_refusal: Option<Instant>,
    /// How often one more is still tried at once, because the limit was learned while others
    /// started or asked and may have held the connections that were missing.
    crowded: u8,
    raise_at: Option<Instant>,
    raise_step: Duration,
    /// The files refused without having got through.
    refused: HashMap<DownloadId, Refused>,
    /// Those refused since anybody was served last.
    refused_by: HashSet<DownloadId>,
    doubt: Option<Doubt>,
    /// When the next file that was refused before may ask.
    refused_next: Option<Instant>,
    refused_step: Duration,
    served_at: Option<Instant>,
    pub(super) refusals: u64,
}

impl Book {
    pub(super) fn open_total(&self) -> usize {
        self.open.values().sum()
    }

    pub(super) fn files_open(&self) -> usize {
        self.open.len()
    }

    pub(super) fn unanswered(&self) -> usize {
        self.asking.len()
    }

    pub(super) fn waiting(&self) -> usize {
        self.waiters.len()
    }

    pub(super) fn wishes(&self, now: Instant) -> usize {
        self.wishes
            .values()
            .filter(|at| now.saturating_duration_since(**at) < WISH)
            .count()
    }

    pub(super) fn since_refusal(&self, now: Instant) -> Option<Duration> {
        self.last_refusal
            .map(|at| now.saturating_duration_since(at))
    }

    /// Connections of `download` that run or are asked for.
    fn of_file(&self, download: DownloadId) -> usize {
        self.open.get(&download).copied().unwrap_or(0)
            + self
                .asking
                .values()
                .filter(|asking| asking.download == download)
                .count()
    }

    pub(super) fn has_connections(&self, download: DownloadId) -> bool {
        self.of_file(download) > 0
    }

    fn ended_within(&self, now: Instant, within: Duration) -> usize {
        self.ended
            .iter()
            .filter(|at| now.saturating_duration_since(**at) < within)
            .count()
    }

    fn reserved(&self) -> usize {
        self.starting
            .values()
            .filter(|start| start.reserved)
            .count()
    }

    /// Seats taken: running, asked for, kept for a starting file, and ended ones the hoster
    /// may still count.
    pub(super) fn taken(&self, now: Instant) -> usize {
        self.open_total()
            + self.asking.len()
            + self.reserved()
            + self.ended_within(now, self.settle_time())
    }

    /// How long an ended connection keeps its seat.
    pub(super) fn settle_time(&self) -> Duration {
        self.settle.max(SETTLE_LEAST)
    }

    pub(super) fn cooling(&self, now: Instant) -> Option<Duration> {
        self.cool_until
            .map(|until| until.saturating_duration_since(now))
            .filter(|left| !left.is_zero())
    }

    /// Drops what is out of date. An account nobody used and that refused nothing for
    /// [`REMEMBERED`] is a new one.
    pub(super) fn tidy(&mut self, now: Instant) {
        while self
            .ended
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= RECENTLY)
        {
            self.ended.pop_front();
        }
        if self.settle_review.is_some_and(|at| now >= at) {
            self.settle /= 2;
            if self.settle <= SETTLE_LEAST {
                self.settle = Duration::ZERO;
            }
            self.settle_review = (!self.settle.is_zero()).then(|| now + self.settle_step);
        }
        self.wishes
            .retain(|_, at| now.saturating_duration_since(*at) < WISH);
        self.refused
            .retain(|_, file| now.saturating_duration_since(file.since) < REMEMBERED);
        let idle = self.open.is_empty() && self.asking.is_empty() && self.starting.is_empty();
        if idle
            && self
                .last_refusal
                .is_some_and(|at| now.saturating_duration_since(at) >= REMEMBERED)
        {
            let waiters = std::mem::take(&mut self.waiters);
            let (refusals, attempts) = (self.refusals, self.attempts);
            *self = Self {
                waiters,
                refusals,
                attempts,
                ..Self::default()
            };
        }
    }

    // ---- files -------------------------------------------------------------------------------

    /// Whether a queued file may start now, which means that its link is made. Where the limit
    /// is known a seat is kept for it; where none is free its wish is noted, for one of `places`
    /// files at most, and the next connection that ends is not given to a running file. Answers
    /// the number of the attempt.
    pub(super) fn admit(
        &mut self,
        download: DownloadId,
        places: usize,
        now: Instant,
    ) -> Option<u64> {
        self.tidy(now);
        self.wants(download, now);
        if !self.may_ask(download, now) {
            self.wishes.remove(&download);
            return None;
        }
        let attempt = self.attempts + 1;
        let start = |reserved, beyond| Start {
            attempt,
            opened: false,
            beyond,
            reserved,
            since: now,
            told: false,
        };
        let cooling = self.cooling(now).is_some();
        // Nothing got through since the refusal: one file finds out for all of them.
        let somebody_starts = self.starting.values().any(|start| !start.opened);
        // A file that was not refused yet does not wait for one that was: files on a broken server
        // would be the one time after time.
        let refused = |file: &DownloadId| self.is_refused(*file);
        let one_asks = (self.careful || !self.refused_by.is_empty())
            && (self
                .starting
                .iter()
                .any(|(file, start)| !start.opened && (refused(&download) || !refused(file)))
                || self
                    .asking
                    .values()
                    .any(|asking| refused(&download) || !refused(&asking.download)));
        let Some(limit) = self.limit else {
            if cooling || one_asks {
                return None;
            }
            return Some(self.start(download, start(false, false)));
        };
        if !cooling && !one_asks {
            // A wish made before this one is served first.
            let before = self.wishes_before(download);
            if self.taken(now) + before + self.files_without(now) < limit.value {
                return Some(self.start(download, start(true, false)));
            }
            // Only a file's further connections were refused so far: whether another file gets
            // one is found out by one file.
            if self.may_find_out(limit, download, now) && !somebody_starts {
                return Some(self.start(download, start(false, false)));
            }
            // Files that never wait for a further connection leave nobody but a new file to try
            // one more. Its link may be made for nothing, so this happens an hour after the last
            // refusal at the earliest, or sooner while that refusal is in doubt.
            let quiet =
                self.doubts() || self.since_refusal(now).is_none_or(|ago| ago >= REMEMBERED);
            if quiet
                && !somebody_starts
                && self.waiters.is_empty()
                && self.asking.is_empty()
                && self.raise_due(now)
                && self.all_run(limit, now)
            {
                return Some(self.start(download, start(false, true)));
            }
        }
        if self.wishes.contains_key(&download) || self.wishes.len() < places {
            self.wishes
                .entry(download)
                .and_modify(|at| *at = now)
                .or_insert(now);
        }
        None
    }

    fn start(&mut self, download: DownloadId, start: Start) -> u64 {
        self.wishes.remove(&download);
        self.attempts = start.attempt;
        self.starting.insert(download, start);
        start.attempt
    }

    fn raise_due(&self, now: Instant) -> bool {
        self.raise_at.is_some_and(|at| now >= at)
    }

    /// Whether every connection of the limit runs, and nothing else holds a seat.
    fn all_run(&self, limit: Limit, now: Instant) -> bool {
        self.open_total() == limit.value && self.taken(now) == limit.value
    }

    /// Whether `download` may ask beyond an unconfirmed or doubted limit: nobody else asks, and
    /// no connection ended a moment ago whose seat it should wait for.
    fn may_find_out(&self, limit: Limit, download: DownloadId, now: Instant) -> bool {
        self.may_settle(download, now)
            .unwrap_or(!limit.confirmed || self.crowded > 0)
            && self.asking.is_empty()
            && self.ended_within(now, self.settle_time()) == 0
    }

    /// The attempt of `download` is over, or never began.
    pub(super) fn attempt_ended(&mut self, download: DownloadId, attempt: u64) {
        if self
            .starting
            .get(&download)
            .is_some_and(|start| start.attempt == attempt)
        {
            self.starting.remove(&download);
        }
    }

    /// Whether `download` has had a connection in this attempt: it goes on with its link.
    pub(super) fn opened(&self, download: DownloadId) -> bool {
        self.starting
            .get(&download)
            .is_some_and(|start| start.opened)
    }

    // ---- connections -------------------------------------------------------------------------

    pub(super) fn wait(&mut self, ticket: u64, download: DownloadId, now: Instant) {
        self.waiters.push(Waiter {
            ticket,
            download,
            since: now,
            host_busy: false,
        });
    }

    pub(super) fn stop_waiting(&mut self, ticket: u64) {
        self.waiters.retain(|waiter| waiter.ticket != ticket);
    }

    pub(super) fn host_busy(&mut self, ticket: u64, busy: bool) {
        if let Some(waiter) = self
            .waiters
            .iter_mut()
            .find(|waiter| waiter.ticket == ticket)
        {
            waiter.host_busy = busy;
        }
    }

    fn keeps_seat(&self, download: DownloadId) -> bool {
        self.starting
            .get(&download)
            .is_some_and(|start| start.reserved)
    }

    /// `ticket` sends its request now.
    pub(super) fn ask(&mut self, ticket: u64, beyond: bool, now: Instant) {
        let Some(waiter) = self
            .waiters
            .iter()
            .find(|waiter| waiter.ticket == ticket)
            .copied()
        else {
            return;
        };
        self.stop_waiting(ticket);
        let first = self.of_file(waiter.download) == 0;
        let mut beyond = beyond;
        if let Some(start) = self.starting.get_mut(&waiter.download) {
            start.reserved = false;
            beyond |= std::mem::take(&mut start.beyond);
        }
        self.asking.insert(
            ticket,
            Asking {
                download: waiter.download,
                first,
                beyond,
                since: now,
            },
        );
    }

    /// `ticket` sent nothing after all.
    pub(super) fn unused(&mut self, ticket: u64) {
        self.asking.remove(&ticket);
    }

    /// The request of `ticket` failed otherwise or was given up before its answer.
    pub(super) fn abandoned(&mut self, ticket: u64, now: Instant) {
        if self.asking.remove(&ticket).is_some() {
            self.ended.push_back(now);
        }
    }

    /// A connection of `download` ended.
    pub(super) fn closed(&mut self, download: DownloadId, now: Instant) {
        if let Some(count) = self.open.get_mut(&download) {
            *count -= 1;
            if *count == 0 {
                self.open.remove(&download);
            }
            self.ended.push_back(now);
        }
    }

    /// The link of a starting file was looked at, which was a connection too, and it was served.
    pub(super) fn looked_at(&mut self, now: Instant) {
        self.refused_by.clear();
        self.refused_last = false;
        self.careful = false;
        self.serves(now);
        self.cooldown = Duration::ZERO;
        self.ended.push_back(now);
    }

    /// The attempt of `download` fetches from somewhere else: it needs no seat, and what is
    /// refused there says nothing of the account.
    pub(super) fn steps_aside(&mut self, download: DownloadId) {
        if let Some(start) = self.starting.get_mut(&download) {
            start.reserved = false;
            start.told = true;
            start.opened = true;
        }
    }

    /// A file that cannot start for another reason wishes for no seat.
    pub(super) fn withdraw(&mut self, download: DownloadId) {
        self.wishes.remove(&download);
        self.wants_no_more(download);
    }
}

#[cfg(test)]
#[path = "book_tests.rs"]
mod tests;
