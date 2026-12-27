//! Whose fault a refusal is. A file that nobody ever served may sit on a broken server, which
//! answers `503` as well, and the account's other files must not pay for it. So its first
//! refusal is a doubt until another file is served where it was not, and what it taught is then
//! taken back. Refused again it teaches nothing: such files ask one at a time and ever more
//! rarely, and nobody waits for them.

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use rd_core::DownloadId;

use super::{super::BACK_IN, Book, COOLDOWN_AT_MOST, Limit, RECENTLY, WISH};

/// How long after the first refusal another file finds out what it meant; doubled whenever that
/// one was refused as well.
const FIND_OUT: Duration = Duration::from_millis(500);
/// How long a file without a connection that was refused asks for nothing at least; from the
/// second refusal on [`BACK_IN`], doubled every time up to [`PAUSE_AT_MOST`], and up to
/// [`PAUSE_ALONE`] once others were served where it was not.
const PAUSE: Duration = Duration::from_millis(500);
const PAUSE_AT_MOST: Duration = Duration::from_secs(8);
const PAUSE_ALONE: Duration = Duration::from_secs(32);
/// How long no file that was refused before asks after one was refused again; doubled while
/// nobody is served.
const NEXT_REFUSED: Duration = Duration::from_millis(500);
const NEXT_REFUSED_AT_MOST: Duration = Duration::from_secs(4);
/// How often others are served where a file was refused, until it is the file's own trouble.
const ITS_OWN: u32 = 3;

/// A file that was refused and not served since.
#[derive(Clone, Copy, Debug)]
pub(super) struct Refused {
    pub(super) since: Instant,
    /// It asks for nothing until then.
    not_before: Instant,
    /// When it was refused last and the seats taken then, until that is explained.
    at: Option<(Instant, usize)>,
    /// How often it was refused.
    times: u32,
    /// How often altogether, also before it was forgiven.
    ever: u32,
    /// When it wanted to start last.
    wanted: Option<Instant>,
    /// How often another file was served where this one was refused.
    alone: u32,
}

/// Files nobody ever served were refused, and nobody else asked since.
#[derive(Clone, Debug)]
pub(super) struct Doubt {
    files: HashSet<DownloadId>,
    /// How often it was asked and refused.
    refusals: u32,
    /// When a new file may find out.
    find_out: Instant,
    /// The limit before the first of them.
    before: Option<Limit>,
}

impl Book {
    /// Notes that `download` was refused, and answers whether it had been before without being
    /// served since.
    pub(super) fn refused_again(&mut self, download: DownloadId, now: Instant) -> bool {
        // With those asked for, kept or just ended: the hoster may have counted them.
        let open = self.taken(now);
        let file = self.refused.entry(download).or_insert(Refused {
            since: now,
            at: None,
            not_before: now,
            times: 0,
            ever: 0,
            wanted: None,
            alone: 0,
        });
        file.at = Some((now, open));
        file.wanted = None;
        let at_most = if file.alone == 0 {
            PAUSE_AT_MOST
        } else {
            PAUSE_ALONE
        };
        file.not_before = now
            + match file.times {
                0 => PAUSE,
                times => (BACK_IN * (1 << (times - 1).min(8))).min(at_most),
            };
        file.times += 1;
        file.ever += 1;
        if file.times == 1 {
            // Forgiven, it may still show that there is a limit, but not what a known one is or
            // how long ended connections count: one on a broken server would do so for ever.
            return file.ever > 1 && self.limit.is_some();
        }
        self.refused_step = (self.refused_step * 2).clamp(NEXT_REFUSED, NEXT_REFUSED_AT_MOST);
        self.refused_next = Some(now + self.refused_step);
        true
    }

    /// The hoster has connections: the pauses for want of any have no reason any more.
    pub(super) fn serves(&mut self, now: Instant) {
        self.served_at = Some(now);
        self.refused_step = Duration::ZERO;
        self.refused_next = None;
        if self.open.is_empty() {
            self.cool_until = None;
        }
    }

    /// Whether the hoster served anybody of late: then a file nobody ever served is no reason for
    /// all to pause.
    pub(super) fn served_lately(&self, now: Instant) -> bool {
        self.served_at
            .is_some_and(|at| now.saturating_duration_since(at) < COOLDOWN_AT_MOST)
    }

    /// A file that was refused is served now, or one where nobody was: so may the others be of
    /// which nothing else is shown, and each has its say again.
    pub(super) fn forgive(&mut self, now: Instant) {
        for file in self.refused.values_mut().filter(|file| file.alone == 0) {
            file.times = 0;
            file.not_before = now;
        }
    }

    /// Whether `download` was refused and nobody like it was served since.
    pub(super) fn is_refused(&self, download: DownloadId) -> bool {
        self.refused
            .get(&download)
            .is_some_and(|file| file.times > 0)
    }

    /// `download` wants to start.
    pub(super) fn wants(&mut self, download: DownloadId, now: Instant) {
        if let Some(file) = self.refused.get_mut(&download) {
            file.wanted = Some(now);
        }
    }

    pub(super) fn wants_no_more(&mut self, download: DownloadId) {
        if let Some(file) = self.refused.get_mut(&download) {
            file.wanted = None;
        }
    }

    /// Whether `download` may ask as far as earlier refusals go: one that was refused pauses,
    /// and only one of those asks at a time.
    pub(super) fn may_ask(&self, download: DownloadId, now: Instant) -> bool {
        let Some(file) = self.refused.get(&download).filter(|file| file.times > 0) else {
            return true;
        };
        let other = |file: &DownloadId| *file != download && self.is_refused(*file);
        // Whoever was refused less often comes first, or files on a broken server that stand
        // ahead in the queue would be the one time after time.
        let before = self.refused.values().any(|other| {
            (1..file.times).contains(&other.times)
                && now >= other.not_before
                && other
                    .wanted
                    .is_some_and(|at| now.saturating_duration_since(at) < WISH)
        });
        !before
            && now >= file.not_before
            && self.refused_next.is_none_or(|at| now >= at)
            && self.of_file(download) == 0
            && !self.asking.values().any(|asking| other(&asking.download))
            && !self
                .starting
                .iter()
                .any(|(file, start)| !start.opened && !start.told && other(file))
    }

    /// Nobody ever served `download`, which was refused; `before` is the limit until then.
    pub(super) fn suspect(&mut self, download: DownloadId, now: Instant, before: Option<Limit>) {
        let doubt = self.doubt.get_or_insert_with(|| Doubt {
            files: HashSet::new(),
            refusals: 0,
            find_out: now,
            before,
        });
        doubt.files.insert(download);
        // Several refused at once are one answer.
        if now >= doubt.find_out {
            doubt.find_out = now + FIND_OUT * (1 << doubt.refusals.min(12));
            doubt.refusals += 1;
        }
    }

    /// Whether somebody should find out what a refusal meant.
    pub(super) fn doubts(&self) -> bool {
        self.doubt.is_some()
    }

    /// Whether `download` may be the one that finds out: a file that runs at once, a new one,
    /// whose link would have to be made, later.
    pub(super) fn may_settle(&self, download: DownloadId, now: Instant) -> Option<bool> {
        let doubt = self.doubt.as_ref()?;
        Some(
            !doubt.files.contains(&download)
                && !self.is_refused(download)
                && (now >= doubt.find_out || self.open.contains_key(&download)),
        )
    }

    /// `download` was served with `total` connections, asked for at `since`. Answers whether
    /// that shows a refusal to have been the refused files' own.
    pub(super) fn settles_doubt(
        &mut self,
        download: DownloadId,
        since: Instant,
        total: usize,
    ) -> bool {
        // Each file by its own refusal: one refused with little running is shown wrong soon.
        let mut own = HashSet::new();
        for (file, refused) in &mut self.refused {
            if refused
                .at
                .is_some_and(|(at, open)| since > at && total > open)
            {
                refused.at = None;
                refused.alone += 1;
                own.insert(*file);
                if refused.alone == ITS_OWN {
                    self.settle = Duration::ZERO;
                    self.settle_review = None;
                }
            }
        }
        let Some(mut doubt) = self.doubt.take() else {
            return false;
        };
        let after = self.last_refusal.is_none_or(|last| since > last);
        let beyond = after && self.limit.is_some_and(|limit| total > limit.value);
        doubt.files.remove(&download);
        let before = doubt.files.len();
        doubt.files.retain(|file| !own.contains(file));
        if !beyond && (before == 0 || !doubt.files.is_empty()) {
            // Nothing is shown yet, also when a file that was refused has its turn now.
            self.doubt = Some(doubt);
            return false;
        }
        self.limit = doubt.before.map(|before| Limit {
            value: before.value.max(total),
            ..before
        });
        true
    }

    /// Whether others were served so often where `download` was refused that it is its own
    /// trouble.
    pub(in crate::account_gate) fn its_own_trouble(&self, download: DownloadId) -> bool {
        self.alone(download) >= ITS_OWN
    }

    /// How often others were served where `download` was refused.
    pub(in crate::account_gate) fn alone(&self, download: DownloadId) -> u32 {
        self.refused.get(&download).map_or(0, |file| file.alone)
    }

    /// Whether a refusal of `download` may be the account's limit: another file of the account
    /// runs or asks, or a connection ended so recently that the hoster may still count it.
    pub(in crate::account_gate) fn others_hold(&self, download: DownloadId, now: Instant) -> bool {
        self.ended_within(now, RECENTLY) > 0
            || self.open.keys().any(|file| *file != download)
            || self
                .asking
                .values()
                .any(|asking| asking.download != download)
    }

    /// How long `download` has been refused.
    pub(in crate::account_gate) fn refused_for(
        &self,
        download: DownloadId,
        now: Instant,
    ) -> Duration {
        self.refused.get(&download).map_or(Duration::ZERO, |file| {
            now.saturating_duration_since(file.since)
        })
    }

    /// The refusal counted as an attempt: the time begins again.
    pub(in crate::account_gate) fn forget_refused(&mut self, download: DownloadId, now: Instant) {
        if let Some(file) = self.refused.get_mut(&download) {
            file.since = now;
        }
    }
}
