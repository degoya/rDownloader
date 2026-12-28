//! `restore.after_live_set_aside` (RD-160-03, recovery matrix): the switch to a restored state
//! stops after the live database was set aside and before the restored one took its place.
#![cfg(feature = "failpoints")]

mod common;
mod roll_back_state;

use common::{PASSPHRASE, WINDOWS_ROOT, windows_archive};
use rd_backup::manifest::DATABASE_PART;
use rd_backup::restore::cutover::{self, Cutover, Layout, PendingRestore, Phase};
use rd_backup::restore::inspect::{ReadLimit, key_for, unpack};
use rd_db::restore_copy;
use tempfile::TempDir;

async fn prepared(archive: &std::path::Path, into: &std::path::Path) {
    let key = key_for(archive, PASSPHRASE).await.expect("key");
    unpack(archive, key, into, ReadLimit::default())
        .await
        .expect("unpack");
    restore_copy::migrate_copy(&into.join(DATABASE_PART))
        .await
        .expect("migrate");
}

#[tokio::test]
async fn a_switch_stopped_between_its_renames_is_finished_by_the_next_start() {
    let directory = TempDir::new().expect("temp");
    let fixture = windows_archive(directory.path(), &[]).await;

    // The live installation: a database in rollback-journal mode, so the database is the
    // first item the switch sets aside.
    let live = directory.path().join("live");
    let unpacked = directory.path().join("live-unpacked");
    prepared(&fixture.archive, &unpacked).await;
    std::fs::create_dir_all(&live).expect("live");
    std::fs::rename(
        unpacked.join(DATABASE_PART),
        live.join("rdownloader.sqlite3"),
    )
    .expect("live database");
    let layout = Layout::new(&live.join("rdownloader.sqlite3"));
    let database = live.join("rdownloader.sqlite3");

    let work = directory.path().join("work");
    prepared(&fixture.archive, &work).await;
    let pending = PendingRestore {
        phase: Phase::Staged,
        staged_at: rd_core::Timestamp::now(),
        archive_name: "fixture.rdbackup".to_owned(),
        backup_created_at: rd_core::Timestamp::now(),
        app_version: "1.6.0-windows".to_owned(),
        minted_secrets: Vec::new(),
        user_files: Vec::new(),
        of_new_installation: false,
    };
    cutover::stage(&layout, &work, &pending).expect("stage");

    {
        let guard = rd_core::failpoint::FailpointGuard::once("restore.after_live_set_aside");
        assert!(cutover::switch(&layout, &pending).is_err());
        assert!(guard.fired(), "the crash point was never reached");
    }
    // The stop: no database where the start looks, the previous one aside, the restored one
    // still staged, and the marker still says staged.
    assert!(!database.exists());
    assert!(layout.previous().join("rdownloader.sqlite3").exists());
    assert!(layout.staged().join(DATABASE_PART).exists());
    assert_eq!(
        cutover::read_marker(&layout)
            .expect("marker")
            .map(|marker| marker.phase),
        Some(Phase::Staged)
    );

    // The restart finishes the switch from exactly there and opens the restored database.
    let outcome = cutover::apply_pending(&layout).expect("start");
    assert!(matches!(outcome, Cutover::Switched(_)), "{outcome:?}");
    let opened = rd_db::Database::open(&database).await.expect("open");
    assert_eq!(
        opened.list_storage_roots().await.expect("roots")[0].path,
        WINDOWS_ROOT
    );
    assert!(layout.previous().join("rdownloader.sqlite3").exists());
    cutover::finish(&layout).expect("finish");
    assert!(!layout.previous().exists());
    assert!(cutover::read_marker(&layout).expect("marker").is_none());
}

/// The way back (RD-1640-12): a roll-back stopped at every crash point it has, at every item, and
/// the starts after it stopped again.
mod roll_back {
    use std::fs;

    use rd_backup::manifest::DATABASE_PART;
    use rd_backup::restore::cutover::{self, Cutover, Layout, Phase};
    use rd_core::failpoint::FailpointGuard;
    use tempfile::TempDir;

    use crate::roll_back_state::{
        CASES, Case, DATABASE, JOURNALS, OLD_JOURNALS, RESTORED, assert_original, old_roll_back,
        staged, switched, write,
    };

    /// In the order a roll-back passes them.
    const POINTS: [&str; 6] = [
        "restore.after_restored_taken_out",
        "restore.after_previous_put_back",
        "restore.after_earlier_failure_removed",
        "restore.after_failed_kept",
        "restore.before_rollback_committed",
        "restore.after_rollback_committed",
    ];

    /// A crash point, and how many passes through it go on before the one that stops.
    type Stop = (&'static str, u32);

    /// What a run of stops begins with.
    #[derive(Clone, Copy, Debug)]
    enum Begin {
        /// A switched installation with an earlier failure's folder.
        Switch,
        /// What an older version's roll-back left after so many file operations.
        OldRollBack(usize),
    }

    impl Begin {
        fn journals(self) -> &'static [&'static str] {
            match self {
                Self::Switch => JOURNALS,
                Self::OldRollBack(_) => OLD_JOURNALS,
            }
        }

        fn lay_out(self, directory: &TempDir, case: Case) -> Layout {
            match self {
                Self::Switch => {
                    let layout = switched(directory, case, JOURNALS);
                    write(&layout.failed().join(DATABASE), b"earlier");
                    write(
                        &layout.failed().join("outcome.json"),
                        br#"{"failed_at":"2026-01-01T00:00:00Z","reason":"earlier","archive_name":null}"#,
                    );
                    layout
                }
                Self::OldRollBack(steps) => {
                    old_roll_back(directory, case, steps).expect("a step of the old roll-back")
                }
            }
        }
    }

    /// One start that stops at `stop`; `false` when it ended without getting there. A marker that
    /// still says `staged` lets a start switch once more, and then the start after it rolls back.
    fn start_until(layout: &Layout, stop: Stop) -> bool {
        let guard = FailpointGuard::after(stop.0, stop.1);
        loop {
            match cutover::apply_pending(layout) {
                Ok(started) => {
                    let database = fs::read_to_string(layout.data().join(DATABASE));
                    assert!(
                        database.is_ok_and(|content| !content.is_empty()),
                        "a start would open an empty database"
                    );
                    if !matches!(started, Cutover::Switched(_)) {
                        return false;
                    }
                }
                Err(error) => {
                    assert!(guard.fired(), "a start refused: {error:#}");
                    return true;
                }
            }
        }
    }

    /// Stops one start after the other at `stops` and lets two more run through. `false` when the
    /// last stop is one that start does not reach.
    fn survives(begin: Begin, case: Case, stops: &[Stop]) -> bool {
        let directory = TempDir::new().expect("temp");
        let layout = begin.lay_out(&directory, case);
        for (index, stop) in stops.iter().enumerate() {
            // The first roll-back runs in the start that switched, whose marker may never have
            // got past `staged`; the next ones are what a new start makes of what is there.
            let stopped = if index == 0 && matches!(begin, Begin::Switch) {
                let guard = FailpointGuard::after(stop.0, stop.1);
                cutover::roll_back(&layout, "stopped").is_err() && guard.fired()
            } else {
                start_until(&layout, *stop)
            };
            if !stopped {
                assert_eq!(index + 1, stops.len(), "{begin:?}, {case:?}: {stops:?}");
                return false;
            }
        }
        let at = format!("{begin:?}, stopped at {stops:?}");
        for _ in 0..2 {
            cutover::apply_pending(&layout).expect("start");
        }
        assert_original(&layout, case, begin.journals(), &at);
        assert!(!layout.marker().exists(), "{case:?}, {at}");
        assert!(!layout.staged().exists(), "{case:?}, {at}");
        assert!(!layout.previous().exists(), "{case:?}, {at}");
        let kept = fs::read_to_string(layout.failed().join(DATABASE_PART)).ok();
        assert_eq!(kept.as_deref(), Some(RESTORED), "{case:?}, {at}");
        let record = cutover::read_failure(&layout).expect("record");
        assert_ne!(record.reason, "earlier", "{case:?}, {at}");
        true
    }

    /// Every run of up to `depth` stops: each point, at each item it passes, and after each of
    /// them the same again for the start that follows. Returns the stops of the first start.
    fn every_run(begin: Begin, case: Case, before: &[Stop], depth: usize) -> Vec<Stop> {
        let mut reached = Vec::new();
        for point in POINTS {
            for skip in 0.. {
                let mut stops = before.to_vec();
                stops.push((point, skip));
                if !survives(begin, case, &stops) {
                    break;
                }
                reached.push((point, skip));
                if depth > 1 {
                    every_run(begin, case, &stops, depth - 1);
                }
            }
        }
        reached
    }

    /// The stops a whole roll-back has in this case: one after each item that moves.
    fn expected(case: Case) -> Vec<Stop> {
        let journals = 3;
        let taken_out = 3 + if case.restored_has_journals {
            journals
        } else {
            0
        };
        let put_back = if case.original_has_all {
            3 + journals
        } else {
            1
        };
        [taken_out, put_back, 1, 1, 1, 1]
            .into_iter()
            .zip(POINTS)
            .flat_map(|(passes, point)| (0..passes).map(move |skip| (point, skip)))
            .collect()
    }

    #[test]
    fn a_roll_back_stopped_at_any_point_is_finished_by_the_next_starts() {
        for case in CASES {
            assert_eq!(every_run(Begin::Switch, case, &[], 1), expected(case));
        }
    }

    #[test]
    fn a_second_roll_back_stopped_at_any_point_is_finished_by_the_next_starts() {
        for case in CASES {
            assert_eq!(every_run(Begin::Switch, case, &[], 2), expected(case));
        }
    }

    /// Journals and folders on the original's side only, which leaves 13 stops and every run of
    /// three of them in reach.
    #[test]
    fn a_third_roll_back_stopped_at_any_point_is_finished_by_the_next_starts() {
        let case = CASES[1];
        assert_eq!(every_run(Begin::Switch, case, &[], 3), expected(case));
    }

    /// The first pass was an older version's, stopped after any of its file operations; the ones
    /// after it are today's, stopped at every point.
    #[test]
    fn the_end_of_an_old_roll_back_can_stop_at_any_point_too() {
        for case in [CASES[0], CASES[3], CASES[5]] {
            for steps in 0.. {
                let directory = TempDir::new().expect("temp");
                if old_roll_back(&directory, case, steps).is_none() {
                    break;
                }
                let reached = every_run(Begin::OldRollBack(steps), case, &[], 1);
                assert!(!reached.is_empty(), "{case:?} after {steps} steps");
            }
        }
    }

    /// A roll-back from the middle of a switch, stopped after each item it set aside.
    #[test]
    fn a_switch_stopped_at_any_item_can_be_rolled_back() {
        for skip in 0..6 {
            let directory = TempDir::new().expect("temp");
            let layout = staged(&directory, JOURNALS);
            let pending = cutover::read_marker(&layout)
                .expect("marker")
                .expect("pending");
            {
                let guard = FailpointGuard::after("restore.after_live_set_aside", skip);
                cutover::switch(&layout, &pending).expect_err("crash point");
                assert!(guard.fired());
            }
            cutover::roll_back(&layout, "the switch failed").expect("roll back");
            assert_original(&layout, CASES[4], JOURNALS, &format!("item {skip}"));
        }
    }

    #[test]
    fn the_reason_of_the_first_pass_stays() {
        let directory = TempDir::new().expect("temp");
        let layout = Begin::Switch.lay_out(&directory, CASES[0]);
        assert_eq!(CASES[0].phase, Phase::Switched);
        {
            let guard = FailpointGuard::once("restore.before_rollback_committed");
            cutover::roll_back(&layout, "the first reason").expect_err("crash point");
            assert!(guard.fired());
        }
        cutover::apply_pending(&layout).expect("start");
        let record = cutover::read_failure(&layout).expect("record");
        assert_eq!(record.reason, "the first reason");
    }
}
