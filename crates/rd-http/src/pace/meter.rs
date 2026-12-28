//! What one request's body counts on the way: its bytes, and what it waited for.
//!
//! The transfer writes a few relaxed counters and never takes a lock; [`super::PaceBook`] reads
//! them once a second. A wait still running is part of what is read, so a drive that takes twenty
//! seconds for one write shows while it does.

use std::{
    sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    time::{Duration, Instant},
};

use tokio::sync::Notify;

/// What a transfer is waiting for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(crate) enum WaitsFor {
    /// The next bytes from the server.
    Hoster = 1,
    /// A speed limit somebody set.
    Limit = 2,
    /// The drive the file is written to.
    Drive = 3,
}

const NOTHING: u8 = 0;

#[derive(Debug)]
pub(crate) struct Meter {
    began: Instant,
    received: AtomicU64,
    written: AtomicU64,
    /// Microseconds waited, by [`WaitsFor`].
    waited: [AtomicU64; 3],
    /// The wait running now, [`NOTHING`] without one, and when it began.
    waiting: AtomicU8,
    since: AtomicU64,
    ended: AtomicBool,
    asked: AtomicBool,
    ask: Notify,
}

/// What a [`Meter`] has counted since it began.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Totals {
    pub(super) received: u64,
    pub(super) written: u64,
    pub(super) hoster: Duration,
    pub(super) limit: Duration,
    pub(super) drive: Duration,
}

impl Totals {
    pub(super) fn add(&mut self, more: Self) {
        self.received += more.received;
        self.written += more.written;
        self.hoster += more.hoster;
        self.limit += more.limit;
        self.drive += more.drive;
    }

    /// What was added since `earlier`. Never negative: a wait read while it ended may have been
    /// counted a moment longer than it was.
    pub(super) fn since(self, earlier: Self) -> Self {
        Self {
            received: self.received.saturating_sub(earlier.received),
            written: self.written.saturating_sub(earlier.written),
            hoster: self.hoster.saturating_sub(earlier.hoster),
            limit: self.limit.saturating_sub(earlier.limit),
            drive: self.drive.saturating_sub(earlier.drive),
        }
    }
}

impl Default for Meter {
    fn default() -> Self {
        Self {
            began: Instant::now(),
            received: AtomicU64::new(0),
            written: AtomicU64::new(0),
            waited: Default::default(),
            waiting: AtomicU8::new(NOTHING),
            since: AtomicU64::new(0),
            ended: AtomicBool::new(false),
            asked: AtomicBool::new(false),
            ask: Notify::new(),
        }
    }
}

fn micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

/// A wait being counted; it ends when this is dropped, a cancelled one too.
pub(crate) struct Waiting<'a> {
    meter: &'a Meter,
    what: WaitsFor,
    from: u64,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let waited = micros(self.meter.began.elapsed()).saturating_sub(self.from);
        self.meter.waiting.store(NOTHING, Ordering::Release);
        self.meter.waited[self.what as usize - 1].fetch_add(waited, Ordering::Release);
    }
}

impl Meter {
    /// Counts a wait for `what` until the answer is dropped.
    pub(crate) fn waits(&self, what: WaitsFor) -> Waiting<'_> {
        let from = micros(self.began.elapsed());
        self.since.store(from, Ordering::Relaxed);
        self.waiting.store(what as u8, Ordering::Release);
        Waiting {
            meter: self,
            what,
            from,
        }
    }

    pub(crate) fn received(&self, bytes: usize) {
        self.received.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    pub(crate) fn wrote(&self, bytes: usize) {
        self.written.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    pub(super) fn totals(&self) -> Totals {
        let now = micros(self.began.elapsed());
        let waiting = self.waiting.load(Ordering::Acquire);
        let since = self.since.load(Ordering::Relaxed);
        let of = |what: WaitsFor| {
            let done = self.waited[what as usize - 1].load(Ordering::Acquire);
            let running = if waiting == what as u8 {
                now.saturating_sub(since)
            } else {
                0
            };
            Duration::from_micros(done.saturating_add(running))
        };
        Totals {
            received: self.received.load(Ordering::Relaxed),
            written: self.written.load(Ordering::Relaxed),
            hoster: of(WaitsFor::Hoster),
            limit: of(WaitsFor::Limit),
            drive: of(WaitsFor::Drive),
        }
    }

    pub(super) fn end(&self) {
        self.ended.store(true, Ordering::Release);
    }

    pub(super) fn has_ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }

    /// Asks the transfer to give up its connection for a new one.
    pub(super) fn ask(&self) {
        self.asked.store(true, Ordering::Release);
        self.ask.notify_one();
    }

    /// Takes [`Self::ask`] back.
    pub(super) fn ask_no_more(&self) {
        self.asked.store(false, Ordering::Release);
    }

    /// Returns once [`Self::ask`] was called.
    pub(crate) async fn asked(&self) {
        while !self.asked.load(Ordering::Acquire) {
            self.ask.notified().await;
        }
    }
}
