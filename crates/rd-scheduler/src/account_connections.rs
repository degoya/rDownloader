//! The connections one hoster account may hold, shared by its files (RD-1600-09).
//!
//! A hoster may limit an account's connections rather than its downloads. DDownload does: with
//! ten chunks a file, two files held every connection the account had, and the third file's
//! link answered `503`. The provider gate (`provider.rs`) counts downloads, so the third was
//! resolved anyway — a new premium link for every retry, which a hoster that bills by the link
//! counts as a whole file each time.
//!
//! Nothing states the limit beforehand, so it is learned: a `503` while the account's other
//! files hold connections — the resolver's answer, the probe's, or every chunk of the file
//! refused — says the account is full at exactly that many. A provider that answers `429` in JSON
//! under status 200 (RD-1630-08) says the same and is taken the same way. The file waits for a free one
//! without spending an attempt, with its link kept for the next (`account_links.rs`); a chunk
//! refused while the file's own others run waits inside the engine (`rd-http`). From then on
//! the account's connections are one pool (requirements from the session, 2026-12-20):
//!
//! - no further file of the account is resolved while none is free, so no link is made that
//!   cannot be used;
//! - a file that starts takes its share of the free ones — free divided by the account's files
//!   that are starting, at least one, at most its own chunk budget — so five files starting on
//!   ten connections run on two each, and one file alone may still run on all ten;
//! - a file that ends gives its connections back to the next file that starts. A running file
//!   keeps the chunks it started with: the engine fixes a file's layout at its start.
//!
//! The limit is learned per account, in memory only (owner, 2026-12-20): it lapses after
//! [`LEARNED_FOR`], or as soon as a file that opened beyond it completes, since the account then
//! holds more than it was learned at — a plan changed, or the `503` was the hoster's own. A file
//! waits for a connection at most [`WAIT_AT_MOST`]; past that the refusal counts like any other
//! failure, so a limit that never frees again does not hold a file for good.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rd_core::{
    AccountId, DownloadFile, DownloadId, Failure, FailureKind, SignedDuration, Timestamp,
};

use crate::SchedulerHandle;

/// The code a file carries while it waits for a free connection of its account.
pub(crate) const CONNECTIONS_FULL_CODE: &str = "download.account_connections_full";

/// How long a waiting file sleeps before the dispatcher asks again; it starts only once a
/// connection is free (`is_full`), so this is a poll, not a wait the hoster asked for.
const RECHECK_SECONDS: i64 = 5;

/// How long a learned limit holds.
const LEARNED_FOR: Duration = Duration::from_secs(60 * 60);

/// How long one file waits for a free connection before the refusal counts as a failure.
const WAIT_AT_MOST: Duration = Duration::from_secs(15 * 60);

/// The limit a `503` said, and when.
#[derive(Debug)]
struct Learned {
    limit: usize,
    at: Instant,
}

/// One account's book.
#[derive(Debug, Default)]
struct Book {
    /// The connections the account was full at, once a `503` said so.
    learned: Option<Learned>,
    /// Files whose attempt runs but that opened no connections yet.
    starting: HashSet<DownloadId>,
    /// Connections each transferring file holds.
    open: HashMap<DownloadId, usize>,
    /// Files that opened while the account held more than its learned limit.
    beyond: HashSet<DownloadId>,
    /// Since when each waiting file waits for a connection.
    waiting: HashMap<DownloadId, Instant>,
}

impl Book {
    fn in_use(&self) -> usize {
        self.open.values().sum()
    }

    fn limit(&mut self) -> Option<usize> {
        if self
            .learned
            .as_ref()
            .is_some_and(|learned| learned.at.elapsed() >= LEARNED_FOR)
        {
            self.forget();
        }
        self.learned.as_ref().map(|learned| learned.limit)
    }

    fn free(&mut self) -> Option<usize> {
        let in_use = self.in_use();
        self.limit().map(|limit| limit.saturating_sub(in_use))
    }

    fn forget(&mut self) {
        self.learned = None;
        self.beyond.clear();
    }
}

/// Every account's book; cheap to clone.
#[derive(Clone, Debug, Default)]
pub(crate) struct AccountConnections {
    books: Arc<Mutex<HashMap<AccountId, Book>>>,
}

impl AccountConnections {
    fn with<T>(&self, account: AccountId, apply: impl FnOnce(&mut Book) -> T) -> T {
        let mut books = self.books.lock().unwrap_or_else(PoisonError::into_inner);
        apply(books.entry(account).or_default())
    }

    /// Whether a further file of `account` must wait before it is resolved: its limit is
    /// known and every connection is held.
    pub(crate) fn is_full(&self, account: AccountId) -> bool {
        self.with(account, |book| book.free() == Some(0))
    }

    /// `download`'s attempt began.
    pub(crate) fn starting(&self, account: AccountId, download: DownloadId) {
        self.with(account, |book| {
            book.starting.insert(download);
        });
    }

    /// The chunks a fresh plan of `download` may have, given `budget`, its own: unchanged while
    /// the account's limit is unknown, else its share of the free connections.
    pub(crate) fn share(&self, account: AccountId, budget: usize) -> usize {
        self.with(account, |book| {
            let Some(free) = book.free() else {
                return budget;
            };
            let starting = book.starting.len().max(1);
            (free / starting).clamp(1, budget.max(1))
        })
    }

    /// `download` opens `connections` now.
    pub(crate) fn opened(&self, account: AccountId, download: DownloadId, connections: usize) {
        self.with(account, |book| {
            book.starting.remove(&download);
            book.waiting.remove(&download);
            book.open.insert(download, connections.max(1));
            if book.limit().is_some_and(|limit| book.in_use() > limit) {
                book.beyond.insert(download);
            }
        });
    }

    /// `download`'s attempt ended: whatever it held is free again. `completed` says the file
    /// got all of its bytes; one that opened beyond the learned limit and did proves the limit
    /// wrong, which is then forgotten.
    pub(crate) fn finished(&self, account: AccountId, download: DownloadId, completed: bool) {
        self.with(account, |book| {
            book.starting.remove(&download);
            book.open.remove(&download);
            if book.beyond.remove(&download) && completed {
                book.forget();
            }
        });
    }

    /// Whether `download` opened beyond its account's learned limit, which only its outcome
    /// can turn into a reason to forget the limit (`finished`).
    pub(crate) fn is_beyond(&self, account: AccountId, download: DownloadId) -> bool {
        self.with(account, |book| book.beyond.contains(&download))
    }

    /// A resolver answered `503` for `download`. When the account holds connections, that is
    /// its limit: learns it and answers `true`, and the file waits for a free connection
    /// without spending an attempt. Without one held it is the hoster's own trouble, and a
    /// file that waited [`WAIT_AT_MOST`] already waits no longer: `false`.
    pub(crate) fn refused(&self, account: AccountId, download: DownloadId) -> bool {
        let now = Instant::now();
        self.with(account, |book| {
            // Its own chunks, when the transfer was refused, never got through: the limit is
            // what the account's other files hold.
            book.starting.remove(&download);
            book.open.remove(&download);
            book.beyond.remove(&download);
            let in_use = book.in_use();
            if in_use == 0 {
                book.waiting.remove(&download);
                return false;
            }
            book.learned = Some(Learned {
                limit: in_use,
                at: now,
            });
            let since = *book.waiting.entry(download).or_insert(now);
            if now.saturating_duration_since(since) >= WAIT_AT_MOST {
                book.waiting.remove(&download);
                return false;
            }
            true
        })
    }

    /// The limit learned for `account`, if any.
    #[cfg(test)]
    pub(crate) fn learned(&self, account: AccountId) -> Option<usize> {
        self.with(account, Book::limit)
    }

    /// Moves `account`'s learned limit and every wait back by `elapsed`, as if that had passed.
    #[cfg(test)]
    pub(crate) fn age(&self, account: AccountId, elapsed: Duration) {
        self.with(account, |book| {
            let back = |at: Instant| at.checked_sub(elapsed).unwrap_or(at);
            if let Some(learned) = book.learned.as_mut() {
                learned.at = back(learned.at);
            }
            for since in book.waiting.values_mut() {
                *since = back(*since);
            }
        });
    }
}

/// Whether `failure` may be the account's connection limit: a `503`, or a provider's own answer
/// that too many connections are open (RD-1630-08).
fn says_connections_full(failure: &Failure) -> bool {
    failure.code.as_deref() == Some(rd_http::CODE_TOO_MANY_CONNECTIONS)
        || failure
            .params
            .get("status")
            .is_some_and(|status| status.starts_with("503"))
}

impl SchedulerHandle {
    /// Whether `failure`, the answer to `file`'s link or to all of its chunks, is its account's connection limit:
    /// a `503`, or a provider's own number for it, while the account holds connections. Then the limit is learned and the file
    /// waits for a free connection without spending an attempt, and this answers `true`.
    pub(crate) async fn waits_for_connection(
        &self,
        file: &DownloadFile,
        failure: &Failure,
    ) -> anyhow::Result<bool> {
        let Some(account) = file.account_id else {
            return Ok(false);
        };
        if !says_connections_full(failure) || !self.account_connections.refused(account, file.id) {
            return Ok(false);
        }
        tracing::warn!(
            code = CONNECTIONS_FULL_CODE,
            download_id = %file.id,
            account_id = %account,
            "the account's connections are all held; the file waits for one"
        );
        let waiting = Failure::coded(
            FailureKind::RateLimited {
                retry_after_seconds: Some(RECHECK_SECONDS.unsigned_abs()),
            },
            CONNECTIONS_FULL_CODE,
            "Every connection of the account is in use; the download starts when one is free.",
        );
        let until = Timestamp::now() + SignedDuration::from_secs(RECHECK_SECONDS);
        self.database
            .wait_uncounted(file.id, waiting, until)
            .await?;
        self.account_links.keep(file.id);
        Ok(true)
    }
}

#[cfg(test)]
#[path = "account_connections_tests.rs"]
mod tests;
