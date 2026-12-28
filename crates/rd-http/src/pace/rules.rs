//! The numbers the pace is judged by, and the judgement of one connection.

use std::{collections::VecDeque, time::Duration};

/// When a connection counts as slow, and when it may be replaced.
#[derive(Clone, Copy, Debug)]
pub struct PaceRules {
    /// How long a connection has to be slow without a break.
    pub slow_for: Duration,
    /// The span a speed has to be held over to count as held.
    pub held_over: Duration,
    /// How long the drive has to hold a transfer up before that is said.
    pub drive_for: Duration,
    /// The wait between the end of the old connection and the new one, and the longer one after
    /// the server refused it because it still counted the old one.
    pub waits: [Duration; 2],
    /// The time between two replacements for one file.
    pub per_file: Duration,
    /// How long a hoster is left alone after a new connection was no faster.
    pub rest: Duration,
}

impl Default for PaceRules {
    fn default() -> Self {
        Self {
            slow_for: Duration::from_secs(60),
            held_over: Duration::from_secs(10),
            drive_for: Duration::from_secs(30),
            waits: [Duration::from_secs(5), Duration::from_secs(15)],
            per_file: Duration::from_secs(10 * 60),
            rest: Duration::from_secs(60 * 60),
        }
    }
}

/// Slow is below this part of the speed the connection has held before.
pub(super) const SLOW_BELOW: f64 = 0.1;
/// A new connection has to be this many times as fast as the slow one was.
pub(super) const WORTH_IT: f64 = 3.0;
/// A speed below this was never fast, so nothing is judged by it.
const HELD_AT_LEAST: f64 = 256.0 * 1024.0;
/// A drive that writes faster than this holds a transfer up without being slow.
const DRIVE_IS_SLOW_BELOW: f64 = 20.0 * 1024.0 * 1024.0;

/// One look at a connection.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Sample {
    pub(super) seconds: f64,
    pub(super) bytes: u64,
    /// The time each request of the connection waited, as a part of `seconds`.
    pub(super) hoster: f64,
    pub(super) drive: f64,
}

/// The last looks at a connection, as long as they may be judged: a speed limit empties them.
#[derive(Debug, Default)]
pub(super) struct Window {
    samples: VecDeque<Sample>,
}

impl Window {
    pub(super) fn push(&mut self, sample: Sample, keep: Duration) {
        self.samples.push_back(sample);
        let mut span: f64 = self.samples.iter().map(|sample| sample.seconds).sum();
        while let Some(first) = self.samples.front()
            && span - first.seconds >= keep.as_secs_f64()
        {
            span -= first.seconds;
            self.samples.pop_front();
        }
    }

    pub(super) fn clear(&mut self) {
        self.samples.clear();
    }

    /// All looks there are, summed up; `None` without one.
    pub(super) fn all(&self) -> Option<Sample> {
        let span: f64 = self.samples.iter().map(|sample| sample.seconds).sum();
        // A little less, so that no rounding of the sum asks for more than there is.
        self.last(Duration::from_secs_f64(span * 0.999))
    }

    /// The looks of the last `span`, summed up; `None` while there are not that many.
    pub(super) fn last(&self, span: Duration) -> Option<Sample> {
        let mut sum = Sample::default();
        for sample in self.samples.iter().rev() {
            sum.seconds += sample.seconds;
            sum.bytes += sample.bytes;
            sum.hoster += sample.hoster * sample.seconds;
            sum.drive += sample.drive * sample.seconds;
            if sum.seconds >= span.as_secs_f64() {
                sum.hoster /= sum.seconds;
                sum.drive /= sum.seconds;
                return Some(sum);
            }
        }
        None
    }
}

impl Window {
    /// Whether no stretch of `stretch` within the last `span` was faster than `bound`: one mean
    /// over the whole span would still hold the last fast seconds. `false` while the looks do not
    /// reach back that far.
    fn stays_below(&self, bound: f64, span: Duration, stretch: Duration) -> bool {
        let (mut seen, mut part) = (0.0, Sample::default());
        for sample in self.samples.iter().rev() {
            seen += sample.seconds;
            part.seconds += sample.seconds;
            part.bytes += sample.bytes;
            let over = seen >= span.as_secs_f64();
            if over || part.seconds >= stretch.as_secs_f64() {
                if part.rate() >= bound {
                    return false;
                }
                part = Sample::default();
            }
            if over {
                return true;
            }
        }
        false
    }
}

impl Sample {
    pub(super) fn rate(&self) -> f64 {
        self.bytes as f64 / self.seconds.max(0.001)
    }
}

/// The speed a connection has held at its best, and what everything together ran at then.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Held {
    pub(super) rate: f64,
    pub(super) together: f64,
}

/// What runs beside a connection right now.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Beside {
    /// Everything this service downloads, the connection included.
    pub(super) together: f64,
    /// The mean of the other connections to the same hoster; `None` without one.
    pub(super) others: Option<f64>,
}

/// Whether the server sends slowly on this connection, by its own standard: far below what it
/// held before, for the whole time, while neither the drive nor a limit is the reason.
///
/// Others may have taken the line meanwhile, or the same line is shared by more connections. So
/// either everything together has become slower as well, or the others are far ahead of this one.
pub(super) fn is_slow(window: &Window, held: Held, beside: Beside, rules: &PaceRules) -> bool {
    let Some(long) = window.last(rules.slow_for) else {
        return false;
    };
    let bound = held.rate * SLOW_BELOW;
    let line_is_free = beside.together < held.together / 2.0
        || beside
            .others
            .is_some_and(|others| long.rate() < others * SLOW_BELOW);
    held.rate >= HELD_AT_LEAST
        && window.stays_below(bound, rules.slow_for, rules.held_over / 2)
        && long.hoster >= 0.8
        && long.drive <= 0.2
        && line_is_free
}

/// Whether the drive is what this connection waits for, and slow: a drive that merely is the
/// narrowest place of a fast transfer is not worth a word.
pub(super) fn drive_is_slow(window: &Window, together: f64, rules: &PaceRules) -> bool {
    window.last(rules.drive_for).is_some_and(|span| {
        span.drive >= 0.7 && span.rate() < DRIVE_IS_SLOW_BELOW && together < DRIVE_IS_SLOW_BELOW
    })
}
