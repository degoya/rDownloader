//! The states a roll-back starts from and stops in (RD-1640-12), for `roll_back_every_stop` and
//! `cutover_crash`. A start moves files and never opens them, so every database, journal and
//! torrent folder is a word that says whose it is.
#![allow(
    dead_code,
    reason = "each test binary uses its own part of this module"
)]

use std::fs;
use std::path::{Path, PathBuf};

use rd_backup::manifest::DATABASE_PART;
use rd_backup::restore::cutover::{Layout, PendingRestore, Phase};
use tempfile::TempDir;

pub const ORIGINAL: &str = "original";
pub const RESTORED: &str = "restored";
pub const DATABASE: &str = "rdownloader.sqlite3";
/// The journals a restore before 1.64 knew of.
pub const OLD_JOURNALS: &[&str] = &["rdownloader.sqlite3-wal", "rdownloader.sqlite3-shm"];
pub const JOURNALS: &[&str] = &[
    "rdownloader.sqlite3-journal",
    "rdownloader.sqlite3-wal",
    "rdownloader.sqlite3-shm",
];
pub const FOLDERS: [&str; 2] = ["torrent-session", "torrents"];

/// What the two installations have besides their databases, and what the marker says.
#[derive(Clone, Copy, Debug)]
pub struct Case {
    pub phase: Phase,
    /// The original has its journals and its torrent folders.
    pub original_has_all: bool,
    /// The restored database was opened and has journals.
    pub restored_has_journals: bool,
}

const fn case(phase: Phase, original_has_all: bool, restored_has_journals: bool) -> Case {
    Case {
        phase,
        original_has_all,
        restored_has_journals,
    }
}

pub const CASES: [Case; 6] = [
    case(Phase::Switched, true, true),
    case(Phase::Switched, true, false),
    case(Phase::Switched, false, true),
    case(Phase::Switched, false, false),
    // The switch could not write its marker, so nothing ever opened the restored database.
    case(Phase::Staged, true, false),
    case(Phase::Staged, false, false),
];

pub fn write(path: &Path, content: &[u8]) {
    fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    fs::write(path, content).expect("file");
}

/// Writes the database `name`, `journals` and the torrent folders of `owner` into `folder`.
pub fn put(folder: &Path, name: &str, journals: &[&str], folders: bool, owner: &str) {
    write(&folder.join(name), owner.as_bytes());
    for journal in journals {
        write(&folder.join(journal), owner.as_bytes());
    }
    if folders {
        for name in FOLDERS {
            write(&folder.join(name).join("whose"), owner.as_bytes());
        }
    }
}

pub fn mark(layout: &Layout, phase: Phase) {
    let pending = PendingRestore {
        phase,
        staged_at: rd_core::Timestamp::now(),
        archive_name: "test.rdbackup".to_owned(),
        backup_created_at: rd_core::Timestamp::now(),
        app_version: "1.6.0".to_owned(),
        minted_secrets: Vec::new(),
        user_files: Vec::new(),
        of_new_installation: false,
    };
    write(
        &layout.marker(),
        &serde_json::to_vec(&pending).expect("marker"),
    );
}

fn journals_if<'a>(there: bool, journals: &'a [&'a str]) -> &'a [&'a str] {
    if there { journals } else { &[] }
}

/// An installation right after its switch, exactly as `switch` leaves it.
pub fn switched(directory: &TempDir, case: Case, journals: &[&str]) -> Layout {
    let data = directory.path().join("live");
    let layout = Layout::new(&data.join(DATABASE));
    let restored = journals_if(case.restored_has_journals, journals);
    put(&data, DATABASE, restored, true, RESTORED);
    let original = journals_if(case.original_has_all, journals);
    put(
        &layout.previous(),
        DATABASE,
        original,
        case.original_has_all,
        ORIGINAL,
    );
    fs::create_dir_all(layout.staged()).expect("staging");
    mark(&layout, case.phase);
    layout
}

/// An installation with a restore staged beside it, before its switch.
pub fn staged(directory: &TempDir, journals: &[&str]) -> Layout {
    let data = directory.path().join("live");
    let layout = Layout::new(&data.join(DATABASE));
    put(&data, DATABASE, journals, true, ORIGINAL);
    put(&layout.staged(), DATABASE_PART, &[], true, RESTORED);
    mark(&layout, Phase::Staged);
    layout
}

/// The roll-back of a version before 1.64 on a switched installation, stopped after `steps` file
/// operations: `restore-failed/` made anew, then each item's restored one moved there and its
/// previous one back, then the record. `None` when it has fewer steps.
pub fn old_roll_back(directory: &TempDir, case: Case, steps: usize) -> Option<Layout> {
    let layout = switched(directory, case, OLD_JOURNALS);
    fs::create_dir_all(layout.failed()).expect("failed");
    let mut done = 0;
    for name in OLD_JOURNALS.iter().chain([&DATABASE]).chain(&FOLDERS) {
        let live = layout.data().join(name);
        for (from, to) in [
            (live.clone(), layout.failed().join(name)),
            (layout.previous().join(name), live.clone()),
        ] {
            if from.exists() {
                if done == steps {
                    return Some(layout);
                }
                fs::rename(from, to).expect("move");
                done += 1;
            }
        }
    }
    if done == steps {
        return Some(layout);
    }
    let record = rd_backup::restore::cutover::FailedRestore {
        failed_at: rd_core::Timestamp::now(),
        reason: "the first reason".to_owned(),
        archive_name: None,
    };
    write(
        &layout.failed().join("outcome.json"),
        &serde_json::to_vec(&record).expect("record"),
    );
    (done + 1 == steps).then_some(layout)
}

/// The original is live: its database with its content, its journals, its torrent folders, and
/// nothing of the restored ones beside it.
pub fn assert_original(layout: &Layout, case: Case, journals: &[&str], at: &str) {
    let read = |path: PathBuf| fs::read_to_string(path).ok();
    let data = layout.data();
    assert_eq!(
        read(data.join(DATABASE)).as_deref(),
        Some(ORIGINAL),
        "{case:?}, {at}"
    );
    let beside = case.original_has_all.then_some(ORIGINAL);
    for name in journals {
        let found = read(data.join(name));
        assert_eq!(found.as_deref(), beside, "{case:?}, {at}: {name}");
    }
    for name in FOLDERS {
        let found = read(data.join(name).join("whose"));
        assert_eq!(found.as_deref(), beside, "{case:?}, {at}: {name}");
        assert_eq!(
            data.join(name).exists(),
            case.original_has_all,
            "{case:?}, {at}: {name}"
        );
    }
}

/// Every path below `folder` with what is in it.
pub fn tree(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).expect("folder") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            found.extend(tree(&path));
            found.push((path, Vec::new()));
        } else {
            let content = fs::read(&path).expect("file");
            found.push((path, content));
        }
    }
    found.sort();
    found
}
