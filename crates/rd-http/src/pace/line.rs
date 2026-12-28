//! One connection to a server, as the book sees it.

use std::{net::SocketAddr, sync::Arc, time::Duration};

use rd_core::{DownloadId, Timestamp};
use rd_limits::ScopedLimiter;

use super::{
    Answered, Meter, PaceHoster, PaceRules, SlowReason,
    meter::Totals,
    report::{PaceConnection, Shares},
    rules::{Beside, Held, Sample, Window, drive_is_slow, is_slow},
};

/// A request that runs over the connection.
#[derive(Debug)]
struct Stream {
    download: DownloadId,
    file: u32,
    meter: Arc<Meter>,
    read: Totals,
    limiter: ScopedLimiter,
    replaceable: bool,
}

/// The slow connection another one took the place of.
#[derive(Clone, Copy, Debug)]
pub(super) struct Replaces {
    pub(super) line: u32,
    /// The bytes that one carried before it became slow.
    pub(super) fast_until: u64,
}

#[derive(Debug)]
pub(super) struct Line {
    pub(super) number: u32,
    pub(super) hoster: Arc<PaceHoster>,
    addresses: Option<(SocketAddr, SocketAddr)>,
    version: http::Version,
    opened_at: Timestamp,
    streams: Vec<Stream>,
    files: Vec<u32>,
    again: bool,
    /// How long nothing was asked for over it.
    pub(super) idle: Duration,
    /// What it is judged by; a speed limit empties it.
    window: Window,
    /// The speed of the last seconds, whatever the reason for it.
    recent: Window,
    pub(super) held: Held,
    bytes: u64,
    pub(super) fast_until: u64,
    shares: Shares,
    pub(super) reason: Option<SlowReason>,
    pub(super) replaces: Option<Replaces>,
}

impl Line {
    pub(super) fn new(number: u32, hoster: &Arc<PaceHoster>, answered: &Answered) -> Self {
        Self {
            number,
            hoster: Arc::clone(hoster),
            addresses: answered.addresses,
            version: answered.version,
            opened_at: Timestamp::now(),
            streams: Vec::new(),
            files: Vec::new(),
            again: false,
            idle: Duration::ZERO,
            window: Window::default(),
            recent: Window::default(),
            held: Held::default(),
            bytes: 0,
            fast_until: 0,
            shares: Shares::default(),
            reason: None,
            replaces: None,
        }
    }

    /// Whether `answered` came over this connection. HTTP/1.1 carries one request at a time.
    pub(super) fn carries(&self, answered: &Answered) -> bool {
        self.addresses.is_some()
            && self.addresses == answered.addresses
            && self.version == answered.version
            && (self.version == http::Version::HTTP_2
                || self.streams.iter().all(|stream| stream.meter.has_ended()))
    }

    pub(super) fn begin(
        &mut self,
        (download, file): (DownloadId, u32),
        meter: Arc<Meter>,
        limiter: ScopedLimiter,
        replaceable: bool,
    ) {
        self.again |= !self.files.is_empty();
        if !self.files.contains(&file) {
            self.files.push(file);
        }
        self.idle = Duration::ZERO;
        self.streams.push(Stream {
            download,
            file,
            meter,
            read: Totals::default(),
            limiter,
            replaceable,
        });
    }

    pub(super) fn is_busy(&self) -> bool {
        !self.streams.is_empty()
    }

    pub(super) fn serves(&self, download: DownloadId) -> bool {
        self.streams
            .iter()
            .any(|stream| stream.download == download)
    }

    /// The files whose requests run over it.
    pub(super) fn downloads(&self) -> Vec<DownloadId> {
        let mut downloads: Vec<_> = self.streams.iter().map(|stream| stream.download).collect();
        downloads.sort_unstable();
        downloads.dedup();
        downloads
    }

    /// Whether every request on it could go on over another connection.
    pub(super) fn is_replaceable(&self) -> bool {
        self.is_busy() && self.streams.iter().all(|stream| stream.replaceable)
    }

    pub(super) fn ask(&self) {
        for stream in &self.streams {
            stream.meter.ask();
        }
    }

    /// Forgets what was measured, after a time nobody looked.
    pub(super) fn start_over(&mut self) {
        self.window.clear();
        self.recent.clear();
        for stream in &mut self.streams {
            stream.read = stream.meter.totals();
        }
        self.streams.retain(|stream| !stream.meter.has_ended());
    }

    /// Reads the counters; what each request counted, by its file's number.
    pub(super) fn read(&mut self, passed: Duration, rules: &PaceRules) -> Vec<(u32, Totals)> {
        if self.streams.is_empty() {
            self.idle += passed;
            self.reason = None;
            return Vec::new();
        }
        let mut counted = Vec::with_capacity(self.streams.len());
        let mut sum = Totals::default();
        let mut limited = false;
        self.streams.retain_mut(|stream| {
            // Asked before the counters are read: what an ended request counted is then complete.
            let ended = stream.meter.has_ended();
            let totals = stream.meter.totals();
            let since = totals.since(stream.read);
            stream.read = totals;
            sum.add(since);
            counted.push((stream.file, since));
            limited |= stream.limiter.binding_limit().is_some();
            !ended
        });
        let seconds = passed.as_secs_f64();
        let busy = seconds * counted.len() as f64;
        self.shares.add(busy, sum);
        self.bytes += sum.received;
        let sample = Sample {
            seconds,
            bytes: sum.received,
            hoster: sum.hoster.as_secs_f64() / busy,
            drive: sum.drive.as_secs_f64() / busy,
        };
        self.recent.push(sample, rules.held_over);
        if limited {
            self.window.clear();
        } else {
            self.window.push(sample, rules.slow_for);
        }
        counted
    }

    /// The speed of the last seconds.
    pub(super) fn flow(&self, rules: &PaceRules) -> f64 {
        self.recent
            .last(rules.held_over)
            .or_else(|| self.recent.all())
            .map_or(0.0, |sample| sample.rate())
    }

    pub(super) fn judge(&mut self, beside: Beside, rules: &PaceRules) {
        if let Some(short) = self.window.last(rules.held_over) {
            let rate = short.rate();
            if rate > self.held.rate {
                self.held = Held {
                    rate,
                    together: beside.together,
                };
            }
            if rate >= self.held.rate / 3.0 {
                self.fast_until = self.bytes;
            }
        }
        self.reason = if !self.is_busy() {
            None
        } else if is_slow(&self.window, self.held, beside, rules) {
            Some(SlowReason::Hoster)
        } else if drive_is_slow(&self.window, beside.together, rules) {
            Some(SlowReason::Drive)
        } else {
            None
        };
    }

    /// The speed over the whole time it takes to call it slow.
    pub(super) fn slow_rate(&self, rules: &PaceRules) -> f64 {
        let span = self.window.last(rules.slow_for);
        span.map_or(0.0, |span| span.rate())
    }

    /// Whether it ran long enough to say whether it is faster than another.
    pub(super) fn has_run(&self, span: Duration) -> bool {
        self.window.last(span).is_some()
    }

    pub(super) fn row(&self) -> PaceConnection {
        let [waited_for_hoster, waited_for_limit, waited_for_drive] = self.shares.percents();
        PaceConnection {
            number: self.number,
            files: self.files.clone(),
            hoster: self.hoster.name.clone(),
            http_version: format!("{:?}", self.version),
            opened_at: self.opened_at,
            busy_seconds: self.shares.passed() as u64,
            bytes: self.bytes,
            reused: self.addresses.map(|_| self.again),
            held_bytes_per_second: self.held.rate as u64,
            last_bytes_per_second: self.recent.all().map_or(0, |sample| sample.rate() as u64),
            fast_until_bytes: self.fast_until,
            waited_for_hoster,
            waited_for_limit,
            waited_for_drive,
            replaces: self.replaces.map(|replaces| replaces.line),
        }
    }
}
