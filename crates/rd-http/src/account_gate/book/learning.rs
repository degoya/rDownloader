//! What an answer of the hoster teaches of an account: the limit from what ran when one more was
//! refused, how long an ended connection still counts, and when one more is tried.

use std::time::{Duration, Instant};

use rd_core::DownloadId;

use super::{
    Book, COOLDOWN, COOLDOWN_AT_MOST, Limit, RAISE, RAISE_AGAIN, RAISE_AT_MOST, RECENTLY,
    SETTLE_AT_MOST, SETTLE_LEAST, SETTLE_REVIEW,
};

/// How often a limit learned in a crowd is looked into at once.
const CROWDED: u8 = 3;

impl Book {
    /// The server serves `ticket`.
    pub(in crate::account_gate) fn accepted(&mut self, ticket: u64, now: Instant) {
        let Some(asking) = self.asking.remove(&ticket) else {
            return;
        };
        let relief = self.open.is_empty() || self.is_refused(asking.download);
        self.serves(now);
        let of_file = self.open.entry(asking.download).or_default();
        *of_file += 1;
        let of_file = *of_file;
        self.most_of_file = self.most_of_file.max(of_file);
        let had = self.last_further.map_or(1, |(file, _)| file);
        self.refused_by.clear();
        if let Some(start) = self.starting.get_mut(&asking.download) {
            start.opened = true;
        }
        self.careful = false;
        self.refused_last = false;
        self.cooldown = Duration::ZERO;
        let total = self.open_total();
        let settled = self.settles_doubt(asking.download, asking.since, total);
        self.refused.remove(&asking.download);
        if relief {
            self.forgive(now);
        }
        if settled {
            // The limit is what it was before.
        } else if let Some(limit) = self.limit
            && total > limit.value
        {
            if self.last_refusal.is_some_and(|at| asking.since <= at) {
                // Asked together with the one that was refused: the limit is what got through.
                self.limit = Some(Limit {
                    value: total,
                    ..limit
                });
            } else if asking.first && !limit.confirmed && self.may_limit_files(had) {
                // Another file got a connection where one file got no more: the hoster counts
                // them for each file.
                self.limit = None;
                self.limits_files_to(had, now);
            } else {
                self.limit = Some(Limit {
                    value: total.max(self.proven),
                    ..limit
                });
                self.raise_step = RAISE;
                self.raise_at = Some(now + RAISE_AGAIN);
            }
        }
        if self.limit.is_none() && self.per_file.is_some_and(|most| of_file > most) {
            self.per_file = Some(of_file);
            self.raise_step = RAISE;
            self.raise_at = Some(now + RAISE_AGAIN);
        }
        self.proven = self.proven.max(total);
    }

    /// Whether the hoster may give each file `most` connections only: no file ever had more, and
    /// the refusal that suggests it did not come while others started and held connections too.
    fn may_limit_files(&self, most: usize) -> bool {
        self.crowded == 0 && self.most_of_file <= most
    }

    /// The hoster counts the connections of each file, and `most` is what one had.
    fn limits_files_to(&mut self, most: usize, now: Instant) {
        self.limit = None;
        self.per_file = Some(most.max(1));
        self.raise_step = RAISE;
        self.raise_at = Some(now + RAISE);
    }

    /// The server has no connection for `ticket`. Answers whether the limit changed.
    pub(in crate::account_gate) fn refused(&mut self, ticket: u64, now: Instant) -> bool {
        let Some(asking) = self.asking.remove(&ticket) else {
            return false;
        };
        if let Some(start) = self.starting.get_mut(&asking.download) {
            start.told = true;
        }
        self.refuse(
            asking.download,
            asking.first,
            asking.beyond,
            asking.since,
            now,
        )
    }

    /// The new connection in place of one of `download`'s was refused more than once. The old one
    /// was served until a moment ago, so this teaches no smaller limit: nobody asks for a while,
    /// and the next refusal is judged like any other.
    pub(in crate::account_gate) fn not_replaced(&mut self, download: DownloadId, now: Instant) {
        self.closed(download, now);
        self.refusals += 1;
        self.cool(now);
    }

    /// The link of `download` was refused before the engine asked: by the plugin's look at it or
    /// the scheduler's. Answers whether the limit changed.
    pub(in crate::account_gate) fn start_refused(
        &mut self,
        download: DownloadId,
        now: Instant,
    ) -> bool {
        let Some(start) = self.starting.get_mut(&download) else {
            return self.refuse(download, true, false, now, now);
        };
        start.reserved = false;
        if std::mem::replace(&mut start.told, true) {
            return false;
        }
        let (since, beyond) = (start.since, std::mem::take(&mut start.beyond));
        self.refuse(download, true, beyond, since, now)
    }

    fn refuse(
        &mut self,
        download: DownloadId,
        first: bool,
        beyond: bool,
        since: Instant,
        now: Instant,
    ) -> bool {
        self.refusals += 1;
        // Served in this attempt: the refusal is about one connection more, not about the file.
        let served = self.open.contains_key(&download) || self.opened(download);
        if !self.open.contains_key(&download) && self.refused_again(download, now) {
            // It had its say.
            return false;
        }
        self.refused_by.insert(download);
        let others = self.refused_by.len() > 1;
        // Sent before the last refusal came: it says nothing new.
        let stale = self.last_refusal.is_some_and(|last| since <= last);
        let open = self.open_total();
        if stale {
            if open == 0
                && others
                && (served || !self.served_lately(now))
                && self.cooling(now).is_none()
            {
                self.cool(now);
            }
            if first && open > 0 && served {
                self.confirm();
            } else if !served {
                self.suspect(download, now, self.limit);
            }
            return false;
        }
        self.last_refusal = Some(now);
        let crowd = self.crowd(download, now);
        if beyond {
            self.raise_later(now);
            if !served {
                self.suspect(download, now, self.limit);
            }
            return false;
        }
        let recently = self.ended_within(now, RECENTLY);
        // Refused where nothing runs, or again with fewer than ran before: something else than
        // one connection too many, and nobody asks for a while. Without that the account only
        // has no further connection, and the next one is asked for when one ends; the seat that
        // was refused is settled as if its connection had just ended.
        let fewer = self.limit.is_some_and(|limit| open < limit.value);
        let again = std::mem::replace(&mut self.refused_last, true);
        // One file nobody ever served may have a broken server of its own; the next one that asks
        // finds out.
        let unexplained = if served {
            open == 0 && self.limit.is_none() || fewer && (again || recently == 0)
        } else {
            open == 0 && (others || again) && !self.served_lately(now)
        };
        if unexplained {
            self.cool(now);
        }
        self.careful |= open == 0;
        if fewer {
            self.ended.push_back(now);
        }
        // Nothing runs: the hoster's own trouble, or the link's.
        let before = self.limit;
        if open == 0 {
            if !served {
                self.suspect(download, now, before);
            }
            return false;
        }
        // While the file's first request is unanswered, a refused further one says nothing of what
        // a file may have.
        if !first && let Some(file) = self.open.get(&download).copied() {
            if let Some((had, total)) = self.last_further
                && had == file
                && total.abs_diff(open) >= 2
                && recently == 0
                && before.is_none_or(|limit| !limit.confirmed)
                && !crowd
                && self.may_limit_files(file)
            {
                // Refused at the same number for the file and another for the account.
                self.limits_files_to(file, now);
                return before.is_some();
            }
            self.last_further = Some((file, open));
        }
        let confirmed =
            served && (first || self.doubts()) || before.is_some_and(|limit| limit.confirmed);
        // The hoster may still count connections that ended a moment ago.
        let counted = open + self.ended_within(now, (self.settle_time() * 2).min(SETTLE_AT_MOST));
        let value = match before {
            // They keep their seats for a while longer, and the limit stands.
            Some(limit) if open < limit.value && recently > 0 && self.settle < SETTLE_AT_MOST => {
                self.settle_longer(now);
                limit.value
            }
            // The word of one file that nobody ever served.
            Some(limit) if !served && !others => limit.value,
            // Not below half at once: a disturbance says little about the limit, and a limit that
            // did become smaller is found in a few steps.
            Some(limit) => counted.max(limit.value.div_ceil(2)).min(limit.value),
            None => open,
        };
        if before.is_none_or(|limit| limit.value != value) {
            self.raise_step = RAISE;
            self.raise_at = Some(now + RAISE);
        }
        self.limit = Some(Limit { value, confirmed });
        self.crowded = match before {
            _ if !crowd => 0,
            Some(limit) if limit.value == value => self.crowded.saturating_sub(1),
            _ => CROWDED,
        };
        if confirmed {
            self.per_file = None;
        }
        if served {
            self.doubt = None;
        } else {
            self.suspect(download, now, before);
        }
        self.limit != before
    }

    /// Whether others than `download` may hold connections that are not counted as running: files
    /// that start look at their link first, and requests are unanswered.
    fn crowd(&self, download: DownloadId, now: Instant) -> bool {
        !self.asking.is_empty()
            || self.ended_within(now, SETTLE_LEAST) > 0
            || self
                .starting
                .iter()
                .any(|(file, start)| *file != download && !start.opened)
    }

    /// Nobody asks for a while, and then one request for all.
    fn cool(&mut self, now: Instant) {
        self.cooldown = (self.cooldown * 2).clamp(COOLDOWN, COOLDOWN_AT_MOST);
        self.cool_until = Some(now + self.cooldown);
        self.careful = true;
    }

    fn confirm(&mut self) {
        self.doubt = None;
        if let Some(limit) = self.limit.as_mut() {
            limit.confirmed = true;
        }
    }

    fn settle_longer(&mut self, now: Instant) {
        self.settle = (self.settle * 2).clamp(SETTLE_LEAST * 2, SETTLE_AT_MOST);
        self.settle_step = (self.settle_step * 2).clamp(SETTLE_REVIEW, RAISE_AT_MOST);
        self.settle_review = Some(now + self.settle_step);
    }

    /// One more than the limit was refused: the next try comes later.
    fn raise_later(&mut self, now: Instant) {
        self.raise_step = (self.raise_step * 2).clamp(RAISE, RAISE_AT_MOST);
        self.raise_at = Some(now + self.raise_step);
        // Refused twice: what ran once does not run any more.
        if self.raise_step > RAISE * 2
            && let Some(limit) = self.limit
        {
            self.proven = limit.value;
        }
    }
}
