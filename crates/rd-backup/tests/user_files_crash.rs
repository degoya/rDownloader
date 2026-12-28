//! The user's own scripts and password list at every crash point of a restore's switch, its end and
//! its way back (RD-1650-19): `restore.after_live_set_aside`, `restore.before_user_files_kept` and
//! the roll-back's points.
#![cfg(feature = "failpoints")]

mod roll_back_state;

use std::fs;
use std::path::{Path, PathBuf};

use rd_backup::manifest::DATABASE_PART;
use rd_backup::restore::cutover::{self, Cutover, Layout, PendingRestore, Phase};
use rd_core::failpoint::FailpointGuard;
use roll_back_state::{DATABASE, JOURNALS, ORIGINAL, RESTORED, put, write};
use tempfile::TempDir;

const USER_FILES: [&str; 2] = ["scripts/run.sh", "passwords.txt"];

/// A complete installation with a complete restore staged beside it.
fn staged(directory: &TempDir) -> Layout {
    let data = directory.path().join("live");
    let layout = Layout::new(&data.join(DATABASE));
    put(&data, DATABASE, JOURNALS, true, ORIGINAL);
    let work = directory.path().join("work");
    put(&work, DATABASE_PART, &[], true, RESTORED);
    for name in USER_FILES {
        write(&data.join(name), ORIGINAL.as_bytes());
        write(&work.join(name), RESTORED.as_bytes());
    }
    let pending = PendingRestore {
        phase: Phase::Staged,
        staged_at: rd_core::Timestamp::now(),
        archive_name: "test.rdbackup".to_owned(),
        backup_created_at: rd_core::Timestamp::now(),
        app_version: "1.65.0".to_owned(),
        minted_secrets: Vec::new(),
        user_files: Vec::new(),
        of_new_installation: false,
    };
    cutover::stage(&layout, &work, &pending).expect("stage");
    layout
}

fn read(path: PathBuf) -> Option<String> {
    fs::read_to_string(path).ok()
}

fn holds(folder: &Path, owner: &str, at: &str) {
    for name in USER_FILES {
        assert_eq!(
            read(folder.join(name)).as_deref(),
            Some(owner),
            "{at}: {name}"
        );
    }
    assert_eq!(read(folder.join(DATABASE)).as_deref(), Some(owner), "{at}");
}

/// How many files below the data directory's entries starting with `prefix` hold `owner`.
fn kept(layout: &Layout, prefix: &str, below: &str) -> Vec<String> {
    fs::read_dir(layout.data())
        .expect("data")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(prefix))
        })
        .filter_map(|path| {
            read(if below.is_empty() {
                path
            } else {
                path.join(below)
            })
        })
        .collect()
}

#[test]
fn a_switch_stopped_at_any_item_brings_the_scripts_and_keeps_the_earlier_ones() {
    let mut stops = 0;
    for skip in 0.. {
        let directory = TempDir::new().expect("temp");
        let layout = staged(&directory);
        let guard = FailpointGuard::after("restore.after_live_set_aside", skip);
        // `apply_pending` would roll back at once; the stop is the switch's.
        let pending = cutover::read_marker(&layout).expect("marker").expect("one");
        let stopped = cutover::switch(&layout, &pending).is_err();
        assert_eq!(stopped, guard.fired());
        drop(guard);
        if !stopped {
            break;
        }
        stops += 1;
        let at = format!("stopped after {skip} items");
        let started = cutover::apply_pending(&layout).expect("start");
        assert!(matches!(started, Cutover::Switched(_)), "{at}: {started:?}");
        holds(layout.data(), RESTORED, &at);
        cutover::finish(&layout).expect("finish");
        for (prefix, below) in [
            ("scripts-before-restore-", "run.sh"),
            ("passwords-before-restore-", ""),
        ] {
            assert_eq!(kept(&layout, prefix, below), vec![ORIGINAL], "{at}");
        }
    }
    // Three journals, the database, two torrent folders, the scripts and the list.
    assert_eq!(stops, 8);
}

/// The marker is gone, so the restore is final, and the folder with the earlier scripts would be
/// the next start's to delete: it keeps them first.
#[test]
fn a_stop_before_the_earlier_scripts_were_kept_loses_none() {
    let directory = TempDir::new().expect("temp");
    let layout = staged(&directory);
    cutover::apply_pending(&layout).expect("start");
    {
        let guard = FailpointGuard::once("restore.before_user_files_kept");
        assert!(cutover::finish(&layout).is_err());
        assert!(guard.fired(), "the crash point was never reached");
    }
    assert!(cutover::read_marker(&layout).expect("marker").is_none());
    assert!(layout.previous().join("scripts/run.sh").exists());

    assert_eq!(
        cutover::apply_pending(&layout).expect("next start"),
        Cutover::Nothing
    );
    holds(layout.data(), RESTORED, "after the stop");
    assert_eq!(
        kept(&layout, "scripts-before-restore-", "run.sh"),
        vec![ORIGINAL]
    );
    assert_eq!(
        kept(&layout, "passwords-before-restore-", ""),
        vec![ORIGINAL]
    );
    assert!(!layout.previous().exists());
}

#[test]
fn a_roll_back_stopped_at_any_point_brings_the_earlier_scripts_back() {
    for point in [
        "restore.after_restored_taken_out",
        "restore.after_previous_put_back",
        "restore.after_earlier_failure_removed",
        "restore.after_failed_kept",
        "restore.before_rollback_committed",
        "restore.after_rollback_committed",
    ] {
        for skip in 0.. {
            let directory = TempDir::new().expect("temp");
            let layout = staged(&directory);
            cutover::apply_pending(&layout).expect("the start that switches");
            let guard = FailpointGuard::after(point, skip);
            let stopped = cutover::roll_back(&layout, "stopped").is_err() && guard.fired();
            drop(guard);
            if !stopped {
                assert!(skip > 0, "{point} was never reached");
                break;
            }
            let at = format!("{point} after {skip}");
            for _ in 0..2 {
                cutover::apply_pending(&layout).expect("start");
            }
            holds(layout.data(), ORIGINAL, &at);
            assert!(!layout.previous().exists(), "{at}");
            assert!(!layout.staged().exists(), "{at}");
            assert_eq!(
                read(layout.failed().join("scripts/run.sh")).as_deref(),
                Some(RESTORED),
                "{at}"
            );
        }
    }
}
