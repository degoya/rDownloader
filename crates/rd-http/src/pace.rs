//! How fast the running transfers are, what holds them up, and the one attempt to replace a
//! connection that became slow (RD-1710-02, RD-1710-03).
//!
//! A server may slow down one connection for good while a new one would be as fast as before.
//! Nothing else notices: a stall is only a connection that sends nothing at all. The book
//! therefore follows every connection by what it carried and what it waited for, and judges it by
//! the speed it held itself. That is what the queue shows as the reason, what the diagnostic
//! bundle lists, and what a replacement starts from.
//!
//! A connection is the one to the server, not a request: several requests share one over HTTP/2,
//! and over HTTP/1.1 the next file goes on with the one before it. It is told by its two
//! addresses, which stay in here.
//!
//! Everything is kept in memory and bounded; the transfers only count (`meter.rs`), and
//! [`PaceBook::tick`] does the rest once a second.

use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use rd_core::{DownloadId, Timestamp};
use rd_limits::ScopedLimiter;
use serde::Serialize;

mod line;
mod meter;
mod replace;
mod report;
mod rules;

use line::Line;
pub(crate) use meter::{Meter, WaitsFor};
use replace::Hoster;
pub(crate) use replace::Replacement;
use report::History;
pub use report::{PaceConnection, PaceEvent, PaceEventKind, PaceMinute, PaceReport};
pub use rules::PaceRules;

/// How long a connection nobody uses is remembered: a little longer than the client keeps it.
const IDLE_AT_MOST: Duration = Duration::from_secs(100);
/// Files whose number is remembered after they ended.
const FILES_AT_MOST: usize = 500;
/// A look this long after the one before means the machine slept, not that nothing came.
const SLEPT: Duration = Duration::from_secs(10);

/// Why a transfer is slow, where the measurement shows it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SlowReason {
    /// Every connection of the file receives far less than it did before.
    Hoster,
    /// The drive takes the bytes slower than they arrive.
    Drive,
}

#[derive(Debug)]
struct File {
    number: u32,
    running: bool,
    /// When a connection of it was last replaced.
    replaced: Option<Instant>,
    touched: Instant,
}

#[derive(Debug, Default)]
struct Book {
    files: HashMap<DownloadId, File>,
    /// By number.
    lines: HashMap<u32, Line>,
    hosters: HashMap<String, Hoster>,
    reasons: HashMap<DownloadId, SlowReason>,
    history: History,
    last_file: u32,
    last_line: u32,
    looked: Option<Instant>,
    /// Whether anything was noted since it was last kept.
    changed: bool,
    /// Whether a hoster refused since that was last asked.
    refused: bool,
}

/// Every running transfer's pace; cheap to clone.
#[derive(Clone, Debug, Default)]
pub struct PaceBook {
    book: Arc<Mutex<Book>>,
    replaces: Arc<AtomicBool>,
    rules: PaceRules,
}

/// Where a file comes from.
#[derive(Clone, Debug)]
pub struct PaceHoster {
    /// What its connections are judged together by. May name a server, so it is never shown.
    pub key: String,
    /// The plugin's name, for the report.
    pub name: String,
}

/// One file's part of the book, for the time of one attempt.
#[derive(Clone, Debug)]
pub struct FilePace {
    book: PaceBook,
    id: DownloadId,
    hoster: Arc<PaceHoster>,
    /// Whether the attempt ended for want of a new connection only.
    link_holds: Arc<AtomicBool>,
}

/// What an answer says of the connection it came over.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Answered {
    pub(crate) version: http::Version,
    /// This side's address and the server's.
    pub(crate) addresses: Option<(SocketAddr, SocketAddr)>,
    /// Whether the rest of the chunk could be asked for on another connection.
    pub(crate) replaceable: bool,
}

impl Answered {
    pub(crate) fn of(response: &reqwest::Response, replaceable: bool) -> Self {
        Self {
            version: response.version(),
            addresses: response
                .extensions()
                .get::<hyper_util::client::legacy::connect::HttpInfo>()
                .map(|info| (info.local_addr(), info.remote_addr())),
            replaceable,
        }
    }
}

/// One request's body: what it counts with, and the connection it belongs to. It ends when this
/// is dropped. The default counts for nobody.
#[derive(Debug, Default)]
pub(crate) struct StreamPace {
    meter: Arc<Meter>,
    line: Option<(FilePace, u32)>,
}

impl StreamPace {
    pub(crate) fn shared_meter(&self) -> Arc<Meter> {
        Arc::clone(&self.meter)
    }

    /// The replacement this connection was asked to make room for.
    pub(crate) fn replacement(&self) -> Option<Replacement> {
        let (file, line) = self.line.as_ref()?;
        Replacement::of(file, *line, &self.meter)
    }
}

impl Drop for StreamPace {
    fn drop(&mut self) {
        self.meter.end();
    }
}

impl PaceBook {
    /// A book with `rules` in place of the ones in force, for a test that cannot wait minutes.
    #[must_use]
    pub fn with_rules(rules: PaceRules) -> Self {
        Self {
            rules,
            ..Self::default()
        }
    }

    fn with<T>(&self, apply: impl FnOnce(&mut Book) -> T) -> T {
        apply(&mut self.book.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Whether a slow connection is replaced. Off until it is set.
    pub fn set_replaces(&self, on: bool) {
        self.replaces.store(on, Ordering::Release);
    }

    /// Goes on with the report an earlier run kept, and notes that the service started.
    pub fn start(&self, kept: Option<PaceReport>) {
        self.with(|book| {
            if let Some(kept) = kept {
                book.history.restore(kept);
                (book.last_file, book.last_line) = book.history.highest();
            }
            let now = Timestamp::now();
            book.history
                .event(now, PaceEventKind::ServiceStarted, None, None);
        });
    }

    /// Opens the page of `id` for one attempt.
    #[must_use]
    pub fn file(&self, id: DownloadId, hoster: PaceHoster) -> FilePace {
        self.with(|book| {
            let now = Instant::now();
            if !book.files.contains_key(&id) {
                book.last_file += 1;
                book.forget_files();
            }
            let number = book.last_file;
            let file = book.files.entry(id).or_insert(File {
                number,
                running: false,
                replaced: None,
                touched: now,
            });
            file.touched = now;
            file.running = true;
            book.changed = true;
            let number = file.number;
            book.history.event(
                Timestamp::now(),
                PaceEventKind::FileStarted,
                Some(number),
                None,
            );
        });
        FilePace {
            book: self.clone(),
            id,
            hoster: Arc::new(hoster),
            link_holds: Arc::default(),
        }
    }

    /// Reads what the transfers counted and judges it. `beside` is the speed of what runs outside
    /// this book: it takes the same line.
    pub fn tick(&self, beside: f64) {
        let replaces = self.replaces.load(Ordering::Acquire);
        self.with(|book| {
            let now = Instant::now();
            let passed = book
                .looked
                .map(|looked| now.saturating_duration_since(looked));
            book.looked = Some(now);
            let at = Timestamp::now();
            let Some(passed) = passed.filter(|passed| *passed <= SLEPT) else {
                for line in book.lines.values_mut() {
                    line.start_over();
                }
                return;
            };
            book.read(at, passed, &self.rules);
            book.judge(beside, &self.rules);
            book.replace(now, at, replaces, &self.rules);
        })
    }

    /// The files being transferred.
    #[must_use]
    pub fn running(&self) -> HashSet<DownloadId> {
        self.with(|book| {
            let running = book.files.iter().filter(|(_, file)| file.running);
            running.map(|(id, _)| *id).collect()
        })
    }

    /// Whether a transfer was noted since the last call.
    #[must_use]
    pub fn take_changed(&self) -> bool {
        self.with(|book| std::mem::take(&mut book.changed))
    }

    /// Notes that what [`Self::take_changed`] answered for could not be kept.
    pub fn not_kept(&self) {
        self.with(|book| book.changed = true);
    }

    /// Whether a hoster refused to continue a file since the last call.
    #[must_use]
    pub fn take_refused(&self) -> bool {
        self.with(|book| std::mem::take(&mut book.refused))
    }

    /// Why each transfer is slow, where that is known.
    #[must_use]
    pub fn reasons(&self) -> HashMap<DownloadId, SlowReason> {
        self.with(|book| book.reasons.clone())
    }

    /// The report of the last two hours.
    #[must_use]
    pub fn report(&self) -> PaceReport {
        self.with(|book| {
            let mut running: Vec<_> = book.lines.values().map(Line::row).collect();
            running.sort_by_key(|row| row.number);
            book.history.report(Timestamp::now(), running)
        })
    }

    /// The hosters that refused to continue a file on a new connection, and until when they are
    /// left alone.
    #[must_use]
    pub fn left_alone(&self) -> Vec<(String, Timestamp)> {
        let now = Timestamp::now();
        self.with(|book| {
            let hosters = book.hosters.iter();
            let mut left: Vec<_> = hosters
                .filter_map(|(key, hoster)| Some((key.clone(), hoster.refused_until?)))
                .filter(|(_, until)| *until > now)
                .collect();
            left.sort();
            left
        })
    }

    /// Restores [`Self::left_alone`] after a restart.
    pub fn leave_alone(&self, hosters: Vec<(String, Timestamp)>) {
        self.with(|book| {
            for (key, until) in hosters {
                book.hosters.entry(key).or_default().refused_until = Some(until);
            }
        });
    }
}

impl FilePace {
    /// Whether the attempt ended while a connection was replaced, and its link was not refused.
    #[must_use]
    pub fn link_holds(&self) -> bool {
        self.link_holds.load(Ordering::Acquire)
    }

    /// How the attempt ended.
    pub fn ended(&self, how: PaceEventKind) {
        self.book.with(|book| {
            let Some(file) = book.files.get_mut(&self.id) else {
                return;
            };
            file.running = false;
            book.changed = true;
            let number = file.number;
            book.reasons.remove(&self.id);
            book.history
                .event(Timestamp::now(), how, Some(number), None);
        });
    }

    /// Notes a request whose answer has begun.
    pub(crate) fn stream(&self, answered: Answered, limiter: &ScopedLimiter) -> StreamPace {
        let meter = Arc::new(Meter::default());
        let line = self.book.with(|book| {
            let file = book.files.get(&self.id).map_or(0, |file| file.number);
            let known = book.lines.values().find(|line| line.carries(&answered));
            let number = known.map(|line| line.number).unwrap_or_else(|| {
                book.last_line += 1;
                let line = Line::new(book.last_line, &self.hoster, &answered);
                book.lines.insert(line.number, line);
                book.last_line
            });
            if let Some(line) = book.lines.get_mut(&number) {
                let replaceable = answered.replaceable;
                line.begin(
                    (self.id, file),
                    Arc::clone(&meter),
                    limiter.clone(),
                    replaceable,
                );
            }
            number
        });
        StreamPace {
            meter,
            line: Some((self.clone(), line)),
        }
    }
}

impl Book {
    /// Makes room for one more file: the longest ended goes first.
    fn forget_files(&mut self) {
        while self.files.len() >= FILES_AT_MOST {
            let ended = self.files.iter().filter(|(_, file)| !file.running);
            let Some(oldest) = ended.min_by_key(|(_, file)| file.touched) else {
                return;
            };
            let oldest = *oldest.0;
            self.files.remove(&oldest);
        }
    }

    /// Takes over what every connection counted since the last look.
    fn read(&mut self, at: Timestamp, passed: Duration, rules: &PaceRules) {
        let mut files: HashMap<u32, (String, u32, meter::Totals)> = HashMap::new();
        for line in self.lines.values_mut() {
            for (file, counted) in line.read(passed, rules) {
                let entry = files
                    .entry(file)
                    .or_insert_with(|| (line.hoster.name.clone(), 0, meter::Totals::default()));
                entry.1 += 1;
                entry.2.add(counted);
            }
        }
        for (file, (hoster, streams, counted)) in files {
            let seconds = passed.as_secs_f64() * f64::from(streams);
            self.changed = true;
            self.history
                .add(at, (file, &hoster), streams, seconds, counted);
        }
        for (_, line) in self.lines.extract_if(|_, line| line.idle >= IDLE_AT_MOST) {
            self.history.connection(line.row());
        }
    }

    /// Says for every connection whether it is slow, and for every file why.
    fn judge(&mut self, beside: f64, rules: &PaceRules) {
        let flows: Vec<(u32, Arc<PaceHoster>, f64)> = self
            .lines
            .values()
            .filter(|line| line.is_busy())
            .map(|line| (line.number, Arc::clone(&line.hoster), line.flow(rules)))
            .collect();
        let together = beside + flows.iter().map(|(_, _, flow)| flow).sum::<f64>();
        for line in self.lines.values_mut() {
            // Only the hoster's own: a stronger server may take the line from a weaker one.
            let others: Vec<f64> = flows
                .iter()
                .filter(|(number, hoster, _)| {
                    *number != line.number && hoster.key == line.hoster.key
                })
                .map(|(_, _, flow)| *flow)
                .collect();
            let others =
                (!others.is_empty()).then(|| others.iter().sum::<f64>() / others.len() as f64);
            line.judge(rules::Beside { together, others }, rules);
        }
        self.reasons.clear();
        for (id, file) in &self.files {
            if !file.running {
                continue;
            }
            let mut reasons = self
                .lines
                .values()
                .filter(|line| line.serves(*id))
                .map(|line| line.reason);
            // Every connection has to say the same; one that still runs well is no reason.
            if let Some(Some(first)) = reasons.next()
                && reasons.all(|reason| reason == Some(first))
            {
                self.reasons.insert(*id, first);
            }
        }
    }
}

#[cfg(test)]
#[path = "pace/book_tests.rs"]
mod book_tests;
#[cfg(test)]
#[path = "pace/tests.rs"]
mod tests;
