//! The speed per hoster (RD-1750-02): what a flush adds, what a range reads, what goes.

use rd_core::{SignedDuration, Timestamp};

use super::{EVERY_HOSTER, HosterSpeedFigures};
use crate::{Database, StatsRetention};

async fn open() -> (tempfile::TempDir, Database) {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = Database::open(directory.path().join("speed.sqlite"))
        .await
        .expect("database");
    (directory, database)
}

fn figures(hoster: &str, via: &str, bytes: u64, peak: u64) -> HosterSpeedFigures {
    HosterSpeedFigures {
        hoster: hoster.to_owned(),
        via: via.to_owned(),
        bytes,
        active_ms: 1_500,
        peak_bytes_per_second: peak,
        line_bytes: bytes * 2,
        limited_ms: 1_000,
        braked_ms: 500,
    }
}

fn moment(text: &str) -> Timestamp {
    text.parse().expect("moment")
}

/// Everything adds up over flushes and days but the highest speed, which stays the highest.
#[tokio::test]
async fn flushes_add_up_and_the_highest_speed_stays_the_highest() {
    let (_directory, database) = open().await;
    let today = moment("2026-12-29T12:00:00Z");
    let yesterday = today - SignedDuration::from_hours(24);
    for (when, peak) in [(yesterday, 900), (today, 400), (today, 300)] {
        database
            .record_hoster_speed_at(
                vec![
                    figures("hoster.example", "", 100, peak),
                    figures("hoster.example", "service", 10, peak),
                    figures(EVERY_HOSTER, "", 110, peak),
                ],
                when,
            )
            .await
            .expect("flush");
    }

    let both = database
        .list_hoster_speed(yesterday.date())
        .await
        .expect("both days");
    let order: Vec<_> = both
        .iter()
        .map(|row| (row.hoster.as_str(), row.via.as_str()))
        .collect();
    assert_eq!(
        order,
        [
            (EVERY_HOSTER, ""),
            ("hoster.example", ""),
            ("hoster.example", "service")
        ],
        "most bytes first, a service in a row of its own"
    );
    assert_eq!(
        both[1],
        HosterSpeedFigures {
            hoster: "hoster.example".to_owned(),
            via: String::new(),
            bytes: 300,
            active_ms: 4_500,
            peak_bytes_per_second: 900,
            line_bytes: 600,
            limited_ms: 3_000,
            braked_ms: 1_500,
        }
    );
    let only_today = database
        .list_hoster_speed(today.date())
        .await
        .expect("today");
    assert_eq!(only_today[1].bytes, 200);
    assert_eq!(only_today[1].peak_bytes_per_second, 400);
}

/// The retention of the statistics reaches these rows, and a day inside it stays.
#[tokio::test]
async fn the_retention_sweep_takes_the_days_past_it() {
    let (_directory, database) = open().await;
    let now = Timestamp::now();
    for days in [0, 80, 100] {
        database
            .record_hoster_speed_at(
                vec![figures("hoster.example", "", 100, 1)],
                now - SignedDuration::from_hours(24 * days),
            )
            .await
            .expect("flush");
    }
    let report = database
        .prune_transfer_stats(StatsRetention {
            hourly_days: 30,
            retention_days: 90,
        })
        .await
        .expect("prune");
    assert_eq!((report.deleted, report.more), (1, false));
    let left = database
        .list_hoster_speed((now - SignedDuration::from_hours(24 * 200)).date())
        .await
        .expect("left");
    assert_eq!(left[0].bytes, 200);
}

/// Clearing the statistics counts these rows and takes them.
#[tokio::test]
async fn clearing_the_statistics_takes_the_speeds() {
    let (_directory, database) = open().await;
    database
        .record_hoster_speed(vec![
            figures("hoster.example", "", 100, 1),
            figures(EVERY_HOSTER, "", 100, 1),
        ])
        .await
        .expect("flush");
    assert_eq!(database.count_transfer_stats().await.expect("count"), 2);
    assert_eq!(database.clear_transfer_stats().await.expect("clear"), 2);
    assert_eq!(database.count_transfer_stats().await.expect("count"), 0);
    assert!(
        database
            .list_hoster_speed(Timestamp::now().date())
            .await
            .expect("list")
            .is_empty()
    );
}
