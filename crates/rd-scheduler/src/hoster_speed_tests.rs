//! The speed per hoster (RD-1750-02): what a look adds, whose it is, and what a stop loses.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use rd_core::{ByteCount, DownloadFigures, DownloadId, DownloadKind, DownloadState, Timestamp};
use rd_db::{Database, EVERY_HOSTER, HosterSpeedFigures, OTHER_ADDRESSES};
use rd_limits::{BindingLimit, LimitSource, TransferScope};

use super::{HosterSpeeds, Look, Place, place_of};

/// A clock and the files of a queue, looked at once a second.
struct Bench {
    speeds: HosterSpeeds,
    now: Instant,
    files: Vec<(DownloadId, DownloadState, u64)>,
    /// The hand-set limit of everything together.
    limit: Option<u64>,
}

impl Bench {
    fn new() -> Self {
        Self {
            speeds: HosterSpeeds::default(),
            now: Instant::now(),
            files: Vec::new(),
            limit: None,
        }
    }

    /// A file that is downloading, with `loaded` bytes on disk; answers its index.
    fn starts(&mut self, place: Place, loaded: u64) -> usize {
        let id = DownloadId::new();
        self.speeds.begins(id, place, TransferScope::default());
        self.files.push((id, DownloadState::Downloading, loaded));
        self.files.len() - 1
    }

    /// `seconds` looks, each file loading its entry of `rates` in every second.
    fn run(&mut self, seconds: u64, rates: &[u64]) {
        for _ in 0..seconds {
            for (file, rate) in self.files.iter_mut().zip(rates) {
                file.2 += rate;
            }
            self.look(Duration::from_secs(1), rates);
        }
    }

    fn look(&mut self, elapsed: Duration, rates: &[u64]) {
        self.now += elapsed;
        // As in the queue: a file that is not downloading has left its slot.
        let running: HashSet<_> = self
            .files
            .iter()
            .filter(|(_, state, _)| *state == DownloadState::Downloading)
            .map(|(id, _, _)| *id)
            .collect();
        let mut asked = running.clone();
        asked.extend(self.speeds.ended(&running));
        let figures: Vec<_> = self
            .files
            .iter()
            .filter(|(id, _, _)| asked.contains(id))
            .map(|(id, state, bytes)| DownloadFigures {
                id: *id,
                state: *state,
                total_bytes: None,
                committed_bytes: ByteCount::new(*bytes).expect("bytes"),
            })
            .collect();
        let rates: HashMap<_, _> = self
            .files
            .iter()
            .zip(rates)
            .map(|((id, _, _), rate)| (*id, *rate))
            .collect();
        let limit = self.limit;
        self.speeds.look(
            &Look {
                now: self.now,
                running: &running,
                figures: &figures,
                rates: &rates,
            },
            |_| {
                limit.map(|bytes_per_second| BindingLimit {
                    bytes_per_second,
                    source: LimitSource::Manual,
                })
            },
        );
    }

    fn measured(&self, hoster: &str) -> Option<HosterSpeedFigures> {
        self.speeds
            .lock()
            .pending
            .iter()
            .find(|(group, _)| group.hoster == hoster)
            .map(|(group, measured)| measured.figures(group))
    }
}

fn hoster(name: &str) -> Place {
    Place::Hoster {
        hoster: name.to_owned(),
        via: String::new(),
    }
}

/// Two files of one hoster: their bytes add up, the time counts once.
#[test]
fn files_of_one_hoster_add_up_and_the_time_counts_once() {
    let mut bench = Bench::new();
    bench.starts(hoster("one.example"), 5_000);
    bench.starts(hoster("one.example"), 0);
    bench.look(Duration::from_secs(1), &[]);
    bench.run(20, &[100, 300]);

    let one = bench.measured("one.example").expect("measured");
    assert_eq!(one.bytes, 8_000, "what was there before is not counted");
    assert_eq!(one.active_ms, 20_000);
    assert_eq!(one.peak_bytes_per_second, 400);
    assert_eq!(one.line_bytes, 8_000);
    assert_eq!((one.limited_ms, one.braked_ms), (0, 0));
}

/// Time in which nothing downloads counts for nobody; a file that hangs counts its time.
#[test]
fn an_idle_time_is_not_counted_and_a_hanging_file_is() {
    let mut bench = Bench::new();
    let file = bench.starts(hoster("one.example"), 0);
    bench.look(Duration::from_secs(1), &[]);
    bench.run(10, &[100]);
    bench.files[file].1 = DownloadState::Paused;
    bench.run(30, &[0]);
    assert_eq!(
        bench.measured("one.example").expect("measured").active_ms,
        10_000,
        "the pause is not counted"
    );
    assert_eq!(
        bench.measured(EVERY_HOSTER).expect("measured").active_ms,
        10_000
    );

    bench.speeds.begins(
        bench.files[file].0,
        hoster("one.example"),
        TransferScope::default(),
    );
    bench.files[file].1 = DownloadState::Downloading;
    bench.look(Duration::from_secs(1), &[0]);
    bench.run(10, &[0]);
    let one = bench.measured("one.example").expect("measured");
    assert_eq!(one.active_ms, 20_000, "the hanging file is");
    assert_eq!(one.bytes, 1_000);
}

/// The bytes between the last look and the end of a file are not lost.
#[test]
fn the_last_bytes_of_a_finished_file_count() {
    let mut bench = Bench::new();
    let file = bench.starts(hoster("one.example"), 0);
    bench.look(Duration::from_secs(1), &[]);
    bench.run(3, &[100]);
    bench.files[file].1 = DownloadState::Completed;
    bench.run(1, &[70]);
    bench.run(5, &[0]);
    let one = bench.measured("one.example").expect("measured");
    assert_eq!((one.bytes, one.active_ms), (370, 4_000));
}

/// Checkpoints arrive in bursts; the highest speed is one of ten seconds, not of one.
#[test]
fn a_burst_is_no_highest_speed() {
    let mut bench = Bench::new();
    bench.starts(hoster("one.example"), 0);
    bench.look(Duration::from_secs(1), &[]);
    for _ in 0..3 {
        bench.run(4, &[0]);
        bench.run(1, &[5_000]);
    }
    let one = bench.measured("one.example").expect("measured");
    assert_eq!(one.peak_bytes_per_second, 1_000);
}

/// A counter that falls, and a gap in which the machine slept, are no measurement.
#[test]
fn a_restart_from_zero_and_a_long_gap_measure_nothing() {
    let mut bench = Bench::new();
    let file = bench.starts(hoster("one.example"), 9_000);
    bench.look(Duration::from_secs(1), &[]);
    bench.files[file].2 = 0;
    bench.look(Duration::from_secs(1), &[0]);
    assert_eq!(bench.measured("one.example").expect("measured").bytes, 0);

    bench.files[file].2 = 1_000_000;
    bench.look(Duration::from_secs(3_600), &[0]);
    let one = bench.measured("one.example").expect("measured");
    assert_eq!((one.bytes, one.active_ms), (0, 1_000));
}

/// Two hosters at once: each has its own bytes and what the line carried meanwhile. Usenet
/// counts for everything, a torrent only for the line.
#[test]
fn what_runs_beside_a_hoster_is_known() {
    let mut bench = Bench::new();
    bench.starts(hoster("one.example"), 0);
    bench.starts(hoster("two.example"), 0);
    bench.starts(place_of(DownloadKind::Usenet, None, None), 0);
    bench.starts(place_of(DownloadKind::Torrent, None, None), 0);
    bench.look(Duration::from_secs(1), &[]);
    bench.run(10, &[10, 20, 30, 1_000]);

    let one = bench.measured("one.example").expect("measured");
    assert_eq!((one.bytes, one.line_bytes), (100, 10_600));
    let all = bench.measured(EVERY_HOSTER).expect("measured");
    assert_eq!((all.bytes, all.peak_bytes_per_second), (600, 60));
    assert_eq!(all.active_ms, 10_000);
    assert_eq!(bench.speeds.lock().pending.len(), 3, "no row for the rest");
}

/// A limit counts as in force while it applies, and as braking only while it is nearly used up.
#[test]
fn a_limit_brakes_only_where_it_is_nearly_reached() {
    let mut bench = Bench::new();
    bench.starts(hoster("one.example"), 0);
    bench.look(Duration::from_secs(1), &[]);
    bench.limit = Some(1_000);
    bench.run(4, &[950]);
    bench.run(6, &[100]);
    bench.limit = None;
    bench.run(5, &[100]);
    let one = bench.measured("one.example").expect("measured");
    assert_eq!(
        (one.active_ms, one.limited_ms, one.braked_ms),
        (15_000, 10_000, 4_000)
    );
}

/// Only a name rDownloader knows is kept, in one spelling, with the service that delivers.
#[test]
fn an_unknown_server_is_one_of_the_other_addresses() {
    let named = |hoster: &str, via: &str| Place::Hoster {
        hoster: hoster.to_owned(),
        via: via.to_owned(),
    };
    assert_eq!(
        place_of(DownloadKind::Http, Some("www.One.Example"), None),
        named("one.example", "")
    );
    assert_eq!(
        place_of(
            DownloadKind::Http,
            Some("one.example"),
            Some("service".to_owned())
        ),
        named("one.example", "service")
    );
    assert_eq!(
        place_of(DownloadKind::Http, None, None),
        named(OTHER_ADDRESSES, "")
    );
    assert_eq!(
        place_of(DownloadKind::Http, Some("intranet"), None),
        named(OTHER_ADDRESSES, "")
    );
    assert_eq!(
        place_of(DownloadKind::Sftp, None, None),
        named(OTHER_ADDRESSES, "")
    );
    assert_eq!(place_of(DownloadKind::Record, None, None), Place::Beside);
}

async fn database(directory: &std::path::Path) -> Database {
    Database::open(directory.join("speed.sqlite"))
        .await
        .expect("database")
}

async fn written(database: &Database) -> u64 {
    database
        .list_hoster_speed(Timestamp::now().date() - rd_core::SignedDuration::from_hours(24))
        .await
        .expect("rows")
        .iter()
        .filter(|row| row.hoster == "one.example")
        .map(|row| row.bytes)
        .sum()
}

/// A flush hands everything over once.
#[tokio::test]
async fn a_flush_writes_what_was_measured_once() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = database(directory.path()).await;
    let mut bench = Bench::new();
    bench.starts(hoster("one.example"), 0);
    bench.look(Duration::from_secs(1), &[]);
    bench.run(3, &[100]);
    bench.speeds.flush(&database).await.expect("flush");
    bench.speeds.flush(&database).await.expect("empty flush");
    assert_eq!(written(&database).await, 300);
}

/// `scheduler.before_hoster_speed_flushed`: what was measured since the last flush goes with
/// the process, and nothing else does.
#[cfg(feature = "failpoints")]
#[tokio::test]
async fn a_crash_before_the_flush_loses_only_what_it_held() {
    use rd_core::failpoint::FailpointGuard;

    let directory = tempfile::tempdir().expect("tempdir");
    let database = database(directory.path()).await;
    let mut before = Bench::new();
    before.starts(hoster("one.example"), 0);
    before.look(Duration::from_secs(1), &[]);
    before.run(3, &[100]);
    before.speeds.flush(&database).await.expect("first flush");
    before.run(2, &[100]);
    let guard = FailpointGuard::once("scheduler.before_hoster_speed_flushed");
    before
        .speeds
        .flush(&database)
        .await
        .expect_err("the crash point stops the flush");
    assert!(guard.fired(), "the crash point was never reached");
    drop(guard);
    drop(before);
    assert_eq!(written(&database).await, 300, "the first flush stays");

    let mut after = Bench::new();
    after.starts(hoster("one.example"), 500);
    after.look(Duration::from_secs(1), &[]);
    after.run(1, &[40]);
    after
        .speeds
        .flush(&database)
        .await
        .expect("after the start");
    assert_eq!(written(&database).await, 340, "nothing is counted twice");
}
