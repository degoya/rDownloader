//! The connections one hoster account may hold, shared by its files for as long as they run
//! (RD-1690-02).
//!
//! A hoster may limit an account's connections and says so only by refusing one more with `503`.
//! Every connection of an account's files therefore takes a [`Seat`] first and gives it back when
//! it ends, however it ends: finished, failed, stopped, or dropped with its task. A seat that is
//! free goes to a file that has no connection yet, then to a queued file that wants to start,
//! and then to a further chunk of the running file that has the fewest.
//!
//! The limit is learned from the refusals (`book.rs`): what counts is what ran at that moment, not
//! what was planned, and a burst of refusals counts once. After one, nobody asks for a while and
//! then one request finds out for all. An ended connection the hoster still counts keeps its seat
//! for some seconds. Now and then one connection more is tried, with a file that runs anyway. All
//! of it is kept in memory only.
//!
//! A download without an account does not come here.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use rd_core::{AccountId, DownloadId, Failure, FailureKind};
use tokio::sync::{Notify, OwnedSemaphorePermit};
use url::Url;

use crate::hostlimit::HostLimits;

mod book;
mod report;

use book::Book;
pub use report::AccountConnectionsReport;
use report::report_limit;

/// The code a file carries while it waits for a free connection of its account.
pub const CONNECTIONS_FULL_CODE: &str = "download.account_connections_full";

/// How often a waiting request looks again by itself; most of what it waits for wakes it.
const LOOK_AGAIN: Duration = Duration::from_millis(250);

/// How long a file that has had no connection yet waits inside the engine. It then goes back to the
/// queue with its link, where the wait is shown.
const FIRST_WAITS: Duration = Duration::from_secs(30);

/// How long a file may be refused before the refusal counts as a failure.
const REFUSED_AT_MOST: Duration = Duration::from_secs(15 * 60);

/// How long a file that lost its last connection to a refusal keeps asking inside the engine,
/// with the link it has, before it goes back to the queue.
const ASKS_ON: Duration = Duration::from_secs(2 * 60);

/// The shortest wait of a file that goes back to the queue for want of a connection.
const BACK_IN: Duration = Duration::from_secs(2);

#[derive(Debug, Default)]
struct Account {
    book: Mutex<Book>,
    changed: Notify,
}

impl Account {
    fn with<T>(&self, apply: impl FnOnce(&mut Book) -> T) -> T {
        apply(&mut self.book.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// [`Self::with`], and whoever waits looks again.
    fn change<T>(&self, apply: impl FnOnce(&mut Book) -> T) -> T {
        let answer = self.with(apply);
        self.changed.notify_waiters();
        answer
    }
}

/// Every account's connections; cheap to clone.
#[derive(Clone, Debug, Default)]
pub struct AccountGates {
    accounts: Arc<Mutex<HashMap<AccountId, Arc<Account>>>>,
}

impl AccountGates {
    fn account(&self, account: AccountId) -> Arc<Account> {
        Arc::clone(
            self.accounts
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(account)
                .or_default(),
        )
    }

    /// Whether `download` may start now, before its link is made; `places` is how many more
    /// files may run at all. The answer holds the file's seat until it is dropped with the
    /// attempt. `None` notes that the file waits.
    #[must_use]
    pub fn admit(
        &self,
        account: AccountId,
        download: DownloadId,
        places: usize,
    ) -> Option<StartingFile> {
        let account = self.account(account);
        let attempt = account.with(|book| book.admit(download, places, Instant::now()))?;
        Some(StartingFile {
            account,
            download,
            attempt,
        })
    }

    /// The gate the connections of `download` go through.
    #[must_use]
    pub fn gate(&self, account: AccountId, download: DownloadId) -> AccountGate {
        AccountGate {
            id: account,
            account: self.account(account),
            download,
        }
    }

    /// `download` fetches from other addresses than its account's hoster: it needs no seat.
    pub fn steps_aside(&self, account: AccountId, download: DownloadId) {
        self.account(account)
            .change(|book| book.steps_aside(download));
    }

    /// `download` waits for something else than a connection.
    pub fn withdraw(&self, account: AccountId, download: DownloadId) {
        self.account(account).change(|book| book.withdraw(download));
    }

    /// The link of a file was looked at and answered: a connection the hoster may count.
    pub fn looked_at(&self, account: AccountId) {
        self.account(account)
            .with(|book| book.looked_at(Instant::now()));
    }

    /// The attempt of `download` ended because a connection was refused, or for want of one.
    /// Answers how long the file waits for the next try without spending an attempt; `None`
    /// where nothing else of the account runs, or the file was refused for too long: then it is
    /// a failure like any other.
    #[must_use]
    pub fn turned_away(
        &self,
        account: AccountId,
        download: DownloadId,
        refused: bool,
    ) -> Option<Duration> {
        let id = account;
        let account = self.account(account);
        let now = Instant::now();
        account.change(|book| {
            if refused && book.start_refused(download, now) {
                report_limit(id, book);
            }
            // Whether it may ask by then is seen when it wants to start, which costs nothing.
            let wait = book.cooling(now).unwrap_or_default().max(BACK_IN);
            if !refused {
                return Some(wait);
            }
            if !book.its_own_trouble(download)
                && book.others_hold(download, now)
                && book.refused_for(download, now) < REFUSED_AT_MOST
            {
                return Some(wait);
            }
            book.forget_refused(download, now);
            None
        })
    }

    /// What is known of every account that was used.
    #[must_use]
    pub fn report(&self) -> Vec<AccountConnectionsReport> {
        let accounts = self
            .accounts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(id, account)| (*id, Arc::clone(account)))
            .collect::<Vec<_>>();
        let now = Instant::now();
        let mut report = accounts
            .into_iter()
            .map(|(account_id, account)| {
                account.with(|book| {
                    book.tidy(now);
                    AccountConnectionsReport::new(account_id, book, now)
                })
            })
            .collect::<Vec<_>>();
        report.sort_by_key(|account| account.account_id.to_string());
        report
    }
}

/// A file whose attempt runs, with the seat kept for it; dropped when the attempt ends.
#[derive(Debug)]
pub struct StartingFile {
    account: Arc<Account>,
    download: DownloadId,
    attempt: u64,
}

impl Drop for StartingFile {
    fn drop(&mut self) {
        let (download, attempt) = (self.download, self.attempt);
        self.account
            .change(|book| book.attempt_ended(download, attempt));
    }
}

/// The way of one file's connections to its account's seats.
#[derive(Clone, Debug)]
pub struct AccountGate {
    id: AccountId,
    account: Arc<Account>,
    download: DownloadId,
}

/// Takes a waiting request out of the book when its future is dropped.
struct Waiting<'a> {
    account: &'a Account,
    ticket: u64,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let ticket = self.ticket;
        // Granted by now, or given up: either way another one may be next.
        self.account.change(|book| book.stop_waiting(ticket));
    }
}

impl AccountGate {
    /// Waits for a seat of the account and a connection to the host of `url`, and takes neither
    /// while the other is missing. `None` once `needed` says there is nothing left to fetch.
    pub(crate) async fn enter(
        &self,
        hosts: &HostLimits,
        url: &Url,
        needed: impl Fn() -> bool,
    ) -> Result<Option<Seat>, Failure> {
        static TICKETS: AtomicU64 = AtomicU64::new(0);
        let ticket = TICKETS.fetch_add(1, Ordering::Relaxed);
        let begun = Instant::now();
        self.account
            .with(|book| book.wait(ticket, self.download, begun));
        let _waiting = Waiting {
            account: &self.account,
            ticket,
        };
        let mut without_since = None;
        loop {
            // Armed before the look, so a change in between is not missed.
            let changed = self.account.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if !needed() {
                return Ok(None);
            }
            match self.try_enter(ticket, || hosts.try_acquire(url)) {
                Turn::Granted(seat) => return Ok(Some(seat)),
                Turn::HostBusy => {
                    self.account.change(|book| book.host_busy(ticket, true));
                    let permit = {
                        let permit = hosts.acquire(url);
                        tokio::pin!(permit);
                        loop {
                            tokio::select! {
                                permit = &mut permit => break permit,
                                () = tokio::time::sleep(LOOK_AGAIN) => {
                                    if !needed() {
                                        return Ok(None);
                                    }
                                }
                            }
                        }
                    };
                    self.account.with(|book| book.host_busy(ticket, false));
                    if !needed() {
                        return Ok(None);
                    }
                    if let Turn::Granted(seat) = self.try_enter(ticket, || Ok(permit)) {
                        return Ok(Some(seat));
                    }
                }
                Turn::Later => {}
            }
            if self.has_connections() {
                without_since = None;
            } else if without_since.get_or_insert_with(Instant::now).elapsed() >= self.waits_for() {
                return Err(connections_full());
            }
            let _ = tokio::time::timeout(LOOK_AGAIN, changed).await;
        }
    }

    fn try_enter(
        &self,
        ticket: u64,
        host: impl FnOnce() -> Result<Option<OwnedSemaphorePermit>, crate::hostlimit::HostBusy>,
    ) -> Turn {
        let now = Instant::now();
        let turn = self.account.with(|book| {
            book.tidy(now);
            let Some((next, beyond)) = book.next(now) else {
                return Turn::Later;
            };
            if next != ticket {
                return Turn::Later;
            }
            match host() {
                Ok(permit) => {
                    book.ask(ticket, beyond, now);
                    Turn::Granted(Seat {
                        id: self.id,
                        account: Arc::clone(&self.account),
                        download: self.download,
                        ticket,
                        state: SeatState::Asked,
                        _host: permit,
                    })
                }
                Err(crate::hostlimit::HostBusy) => Turn::HostBusy,
            }
        });
        if matches!(turn, Turn::Granted(_)) {
            // There may be room for the next one as well.
            self.account.changed.notify_waiters();
        }
        turn
    }

    /// How long the file waits here while it has no connection.
    fn waits_for(&self) -> Duration {
        if self.account.with(|book| book.opened(self.download)) {
            REFUSED_AT_MOST
        } else {
            FIRST_WAITS
        }
    }

    /// Whether the file, refused a moment ago, asks again inside the engine: it runs on other
    /// connections, or it had one in this attempt and the others of the account explain the
    /// refusal.
    pub(crate) fn asks_on(&self) -> bool {
        let now = Instant::now();
        self.account.with(|book| {
            book.has_connections(self.download)
                || (book.opened(self.download)
                    && !book.its_own_trouble(self.download)
                    && book.others_hold(self.download, now)
                    && book.refused_for(self.download, now) < ASKS_ON)
        })
    }

    /// Whether every connection the account may have is taken.
    pub(crate) fn is_full(&self) -> bool {
        self.account.with(|book| book.is_full(Instant::now()))
    }

    /// Whether the file has a connection that runs or is asked for.
    pub(crate) fn has_connections(&self) -> bool {
        self.account
            .with(|book| book.has_connections(self.download))
    }
}

enum Turn {
    Granted(Seat),
    HostBusy,
    Later,
}

/// What a file that found no free connection says of it.
fn connections_full() -> Failure {
    Failure::coded(
        FailureKind::RateLimited {
            retry_after_seconds: Some(BACK_IN.as_secs()),
        },
        CONNECTIONS_FULL_CODE,
        "Every connection of the account is in use; the download starts when one is free.",
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SeatState {
    Asked,
    Open,
    /// The book knows already how it went.
    Settled,
}

/// One connection of an account; its place is free again when this is dropped.
#[derive(Debug)]
pub(crate) struct Seat {
    id: AccountId,
    account: Arc<Account>,
    download: DownloadId,
    ticket: u64,
    state: SeatState,
    _host: Option<OwnedSemaphorePermit>,
}

impl Seat {
    /// The server serves the connection.
    pub(crate) fn accepted(&mut self) {
        if self.state == SeatState::Asked {
            self.state = SeatState::Open;
            let ticket = self.ticket;
            self.account
                .change(|book| book.accepted(ticket, Instant::now()));
        }
    }

    /// The server refused it for want of connections.
    pub(crate) fn refused(&mut self) {
        if self.state == SeatState::Asked {
            self.state = SeatState::Settled;
            let (ticket, id) = (self.ticket, self.id);
            self.account.change(|book| {
                if book.refused(ticket, Instant::now()) {
                    report_limit(id, book);
                }
            });
        }
    }

    /// Its connection was given up for a new one, and the server had no place for that.
    pub(crate) fn not_replaced(mut self) {
        self.state = SeatState::Settled;
        let download = self.download;
        self.account
            .change(|book| book.not_replaced(download, Instant::now()));
    }

    /// Nothing was sent.
    pub(crate) fn unused(mut self) {
        self.state = SeatState::Settled;
        let ticket = self.ticket;
        self.account.change(|book| book.unused(ticket));
    }

    /// Whether the connection goes on with the next chunk or leaves its seat to another file.
    pub(crate) fn goes_on(&self) -> bool {
        self.account
            .with(|book| book.goes_on(self.download, Instant::now()))
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        let (ticket, download) = (self.ticket, self.download);
        let now = Instant::now();
        match self.state {
            SeatState::Asked => self.account.change(|book| book.abandoned(ticket, now)),
            SeatState::Open => self.account.change(|book| book.closed(download, now)),
            SeatState::Settled => {}
        }
    }
}

#[cfg(test)]
#[path = "account_gate/gate_tests.rs"]
mod tests;
