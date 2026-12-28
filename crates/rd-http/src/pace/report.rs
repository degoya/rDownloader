//! What the diagnostic bundle says of the pace: the last two hours by the minute, the
//! connections, and what happened when.
//!
//! Files and connections are numbers counted by this book, a hoster is its plugin's name. No
//! name of a file, link, address, server or account ever gets here.

use std::collections::VecDeque;

use rd_core::Timestamp;
use serde::{Deserialize, Serialize};

use super::meter::Totals;

/// How far back the report goes.
const MINUTES: i64 = 120;
/// Lines of each list at most, however many files run at once.
const MINUTE_ROWS: usize = 720;
const CONNECTION_ROWS: usize = 120;
const EVENT_ROWS: usize = 240;

/// One file in one minute.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PaceMinute {
    pub at: Timestamp,
    pub file: u32,
    pub hoster: String,
    pub bytes: u64,
    /// The most connections it had at once.
    pub connections: u32,
    /// What its connections spent their time on, in percent; the rest is their own work.
    pub waited_for_hoster: u8,
    pub waited_for_limit: u8,
    pub waited_for_drive: u8,
    /// How fast the drive took the bytes while it was asked to.
    pub drive_bytes_per_second: Option<u64>,
}

/// One connection to a server.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PaceConnection {
    pub number: u32,
    pub files: Vec<u32>,
    pub hoster: String,
    pub http_version: String,
    pub opened_at: Timestamp,
    /// How long bytes were asked for over it.
    pub busy_seconds: u64,
    pub bytes: u64,
    /// Whether a later request went over it again; `None` where that cannot be seen.
    pub reused: Option<bool>,
    /// The best speed it held, and the last one.
    pub held_bytes_per_second: u64,
    pub last_bytes_per_second: u64,
    /// The bytes it had carried when it was fast for the last time.
    pub fast_until_bytes: u64,
    pub waited_for_hoster: u8,
    pub waited_for_limit: u8,
    pub waited_for_drive: u8,
    /// The slow connection it took the place of.
    pub replaces: Option<u32>,
}

/// What happened to the transfers.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PaceEventKind {
    ServiceStarted,
    FileStarted,
    FileFinished,
    /// Paused, removed, or the service stopped.
    FileStopped,
    FileFailed,
    /// A slow connection was given up for a new one.
    ConnectionReplaced,
    /// The new connection was fast.
    ReplacementHelped,
    /// The new connection was no faster; the hoster is left alone for an hour.
    ReplacementDidNotHelp,
    /// The server did not continue the file on a new connection; it is not tried again.
    ReplacementRefused,
    /// The new connection became slow after a similar amount: the hoster means it.
    HosterLimitAccepted,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PaceEvent {
    pub at: Timestamp,
    pub event: PaceEventKind,
    pub file: Option<u32>,
    pub connection: Option<u32>,
}

/// The whole report, oldest first; also what is kept across a restart.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct PaceReport {
    pub minutes: Vec<PaceMinute>,
    pub connections: Vec<PaceConnection>,
    pub events: Vec<PaceEvent>,
}

/// Time waited and time passed, for the shares.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Shares {
    passed: f64,
    waited: Totals,
}

impl Shares {
    pub(super) fn add(&mut self, seconds: f64, waited: Totals) {
        self.passed += seconds;
        self.waited.add(waited);
    }

    pub(super) const fn passed(&self) -> f64 {
        self.passed
    }

    pub(super) const fn bytes(&self) -> u64 {
        self.waited.received
    }

    fn percent(&self, waited: std::time::Duration) -> u8 {
        (waited.as_secs_f64() * 100.0 / self.passed.max(0.001))
            .round()
            .min(100.0) as u8
    }

    /// Hoster, limit and drive in percent.
    pub(super) fn percents(&self) -> [u8; 3] {
        [
            self.percent(self.waited.hoster),
            self.percent(self.waited.limit),
            self.percent(self.waited.drive),
        ]
    }

    fn drive_rate(&self) -> Option<u64> {
        let seconds = self.waited.drive.as_secs_f64();
        (seconds > 0.0 && self.waited.written > 0)
            .then(|| (self.waited.written as f64 / seconds) as u64)
    }
}

/// The minute a file is in.
#[derive(Debug)]
struct Open {
    at: Timestamp,
    file: u32,
    hoster: String,
    connections: u32,
    shares: Shares,
}

impl Open {
    fn row(&self) -> PaceMinute {
        let [waited_for_hoster, waited_for_limit, waited_for_drive] = self.shares.percents();
        PaceMinute {
            at: self.at,
            file: self.file,
            hoster: self.hoster.clone(),
            bytes: self.shares.bytes(),
            connections: self.connections,
            waited_for_hoster,
            waited_for_limit,
            waited_for_drive,
            drive_bytes_per_second: self.shares.drive_rate(),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct History {
    minutes: VecDeque<PaceMinute>,
    connections: VecDeque<PaceConnection>,
    events: VecDeque<PaceEvent>,
    open: Vec<Open>,
}

fn push<T>(rows: &mut VecDeque<T>, row: T, most: usize) {
    rows.push_back(row);
    while rows.len() > most {
        rows.pop_front();
    }
}

fn minute_of(at: Timestamp) -> Timestamp {
    let seconds = at.unix_seconds();
    Timestamp::from_unix_seconds(seconds - seconds.rem_euclid(60)).unwrap_or(at)
}

impl History {
    /// Goes on with what an earlier run of the service left.
    pub(super) fn restore(&mut self, report: PaceReport) {
        self.minutes = report.minutes.into();
        self.connections = report.connections.into();
        self.events = report.events.into();
    }

    /// The highest numbers of a file and a connection in it.
    pub(super) fn highest(&self) -> (u32, u32) {
        let files = self.minutes.iter().map(|row| row.file);
        let events = self.events.iter().filter_map(|row| row.file);
        let connections = self.connections.iter().map(|row| row.number);
        let replaced = self.events.iter().filter_map(|row| row.connection);
        (
            files.chain(events).max().unwrap_or_default(),
            connections.chain(replaced).max().unwrap_or_default(),
        )
    }

    pub(super) fn event(
        &mut self,
        at: Timestamp,
        event: PaceEventKind,
        file: Option<u32>,
        connection: Option<u32>,
    ) {
        let row = PaceEvent {
            at,
            event,
            file,
            connection,
        };
        push(&mut self.events, row, EVENT_ROWS);
    }

    pub(super) fn connection(&mut self, row: PaceConnection) {
        push(&mut self.connections, row, CONNECTION_ROWS);
    }

    /// Adds what the connections of `file` did in the last `seconds`.
    pub(super) fn add(
        &mut self,
        at: Timestamp,
        (file, hoster): (u32, &str),
        connections: u32,
        seconds: f64,
        waited: Totals,
    ) {
        let at = minute_of(at);
        self.close_before(at);
        let index = self.open.iter().position(|open| open.file == file);
        let index = index.unwrap_or_else(|| {
            self.open.push(Open {
                at,
                file,
                hoster: hoster.to_owned(),
                connections: 0,
                shares: Shares::default(),
            });
            self.open.len() - 1
        });
        let open = &mut self.open[index];
        open.connections = open.connections.max(connections);
        open.shares.add(seconds, waited);
    }

    /// Writes down the minutes that are over, and forgets what is older than the report.
    fn close_before(&mut self, minute: Timestamp) {
        for open in self.open.extract_if(.., |open| open.at != minute) {
            push(&mut self.minutes, open.row(), MINUTE_ROWS);
        }
        let oldest = minute.unix_millis() - MINUTES * 60_000;
        let old = |at: Timestamp| at.unix_millis() < oldest;
        while self.minutes.front().is_some_and(|row| old(row.at)) {
            self.minutes.pop_front();
        }
        while self.events.front().is_some_and(|row| old(row.at)) {
            self.events.pop_front();
        }
        self.connections.retain(|row| {
            !old(row.opened_at)
                || self
                    .minutes
                    .front()
                    .is_some_and(|first| row.files.contains(&first.file))
        });
    }

    /// The report with `running`, the connections that are still open.
    pub(super) fn report(&mut self, at: Timestamp, running: Vec<PaceConnection>) -> PaceReport {
        self.close_before(minute_of(at));
        let open = self.open.iter().map(Open::row);
        let mut connections: Vec<_> = self.connections.iter().cloned().chain(running).collect();
        let surplus = connections.len().saturating_sub(CONNECTION_ROWS);
        connections.drain(..surplus);
        PaceReport {
            minutes: self.minutes.iter().cloned().chain(open).collect(),
            connections,
            events: self.events.iter().cloned().collect(),
        }
    }
}
