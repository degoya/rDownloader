//! A roll-back that ended early and runs again (RD-1640-12). `apply_pending` moves files and never
//! opens a database, so the two installations are plain files with a word in them that says whose
//! they are, and every state is built by hand exactly as the stop leaves it on disk.
//!
//! What every case asks for: after two more starts the installation the restore set aside is in
//! place, byte for byte, with its journals and its torrent folders and nothing of the restore.

mod roll_back_state;

use std::fs;
use std::path::{Path, PathBuf};

use rd_backup::manifest::DATABASE_PART;
use rd_backup::restore::cutover::{self, Cutover, Layout, MARKER, PendingRestore, Phase};
use roll_back_state::tree;
use tempfile::TempDir;

const DATABASE: &str = "rdownloader.sqlite3";
const WAL: &str = "rdownloader.sqlite3-wal";
const SHM: &str = "rdownloader.sqlite3-shm";
const FOLDERS: [&str; 2] = ["torrent-session", "torrents"];
const ORIGINAL: &str = "original";
const RESTORED: &str = "restored";
const EARLIER: &str = "of an earlier restore";

/// An installation's data directory, with nothing in it yet.
struct Place {
    _directory: TempDir,
    layout: Layout,
    failed: PathBuf,
}

impl Place {
    fn new() -> Self {
        let directory = TempDir::new().expect("temp");
        let data = directory.path().join("live");
        fs::create_dir_all(&data).expect("data");
        Self {
            layout: Layout::new(&data.join(DATABASE)),
            failed: data.join("restore-failed"),
            _directory: directory,
        }
    }

    fn data(&self) -> PathBuf {
        self.layout.data().to_path_buf()
    }

    /// The folders a switch leaves: the staging and `restore-previous/`, both still empty.
    fn switched(phase: Phase) -> Self {
        let place = Self::new();
        fs::create_dir_all(place.layout.staged()).expect("staged");
        fs::create_dir_all(place.layout.previous()).expect("previous");
        place.mark(phase);
        place
    }

    fn mark(&self, phase: Phase) {
        let marker = serde_json::to_vec_pretty(&pending(phase)).expect("marker");
        fs::write(self.data().join(MARKER), marker).expect("marker");
    }

    /// Two more starts: the first ends the roll-back, the second has nothing left to do.
    fn two_more_starts(&self) {
        let first = cutover::apply_pending(&self.layout).expect("first start");
        assert!(matches!(first, Cutover::RolledBack { .. }), "{first:?}");
        let second = cutover::apply_pending(&self.layout).expect("second start");
        assert_eq!(second, Cutover::Nothing);
        assert!(!self.layout.staged().exists());
        assert!(!self.layout.previous().exists());
    }

    /// The original's database and torrent folders are live, and exactly `journals` beside them.
    fn original_is_back(&self, journals: &[&str]) {
        assert_eq!(read(&self.data().join(DATABASE)), ORIGINAL);
        for journal in [WAL, SHM] {
            let live = self.data().join(journal);
            assert_eq!(live.exists(), journals.contains(&journal), "{journal}");
            if live.exists() {
                assert_eq!(read(&live), ORIGINAL, "{journal}");
            }
        }
        for folder in FOLDERS {
            assert_eq!(whose(&self.data(), folder), ORIGINAL, "{folder}");
        }
    }
}

fn pending(phase: Phase) -> PendingRestore {
    PendingRestore {
        phase,
        staged_at: rd_core::Timestamp::now(),
        archive_name: "test.rdbackup".to_owned(),
        backup_created_at: rd_core::Timestamp::now(),
        app_version: "1.6.0".to_owned(),
        minted_secrets: vec!["vault://minted".to_owned()],
        user_files: Vec::new(),
        of_new_installation: false,
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn put_files(folder: &Path, names: &[&str], owner: &str) {
    fs::create_dir_all(folder).expect("folder");
    for name in names {
        fs::write(folder.join(name), owner).expect("file");
    }
}

/// The torrent folders of `owner` in `folder`, each with one file that says so.
fn put_folders(folder: &Path, names: &[&str], owner: &str) {
    for name in names {
        put_files(&folder.join(name), &["whose"], owner);
    }
}

fn whose(folder: &Path, name: &str) -> String {
    read(&folder.join(name).join("whose"))
}

/// A prepared restore in `into`, as the service hands it to `stage`.
fn prepare(into: &Path) {
    put_files(into, &[DATABASE_PART], RESTORED);
    put_folders(into, &FOLDERS, RESTORED);
}

/// The first pass put everything back and stopped before the record was complete: a full disk, or
/// a power loss.
#[test]
fn a_roll_back_stopped_before_its_record_keeps_the_original() {
    let place = Place::switched(Phase::Switched);
    put_files(&place.data(), &[DATABASE, WAL, SHM], ORIGINAL);
    put_folders(&place.data(), &FOLDERS, ORIGINAL);
    put_files(&place.failed, &[DATABASE, WAL], RESTORED);
    put_folders(&place.failed, &FOLDERS, RESTORED);

    place.two_more_starts();
    place.original_is_back(&[WAL, SHM]);
    // Dismissing the failure in the interface takes nothing of the installation with it.
    cutover::discard(&place.layout).expect("discard");
    place.original_is_back(&[WAL, SHM]);
}

/// The first pass wrote its record too and stopped before it removed the marker.
#[test]
fn a_roll_back_stopped_before_its_marker_went_keeps_the_original() {
    let place = Place::switched(Phase::Switched);
    put_files(&place.data(), &[DATABASE], ORIGINAL);
    put_folders(&place.data(), &FOLDERS, ORIGINAL);
    put_files(&place.failed, &[DATABASE], RESTORED);
    put_folders(&place.failed, &FOLDERS, RESTORED);
    let record = cutover::FailedRestore {
        failed_at: rd_core::Timestamp::now(),
        reason: "the first reason".to_owned(),
        archive_name: None,
    };
    let record = serde_json::to_vec_pretty(&record).expect("record");
    fs::write(place.failed.join("outcome.json"), record).expect("record");

    place.two_more_starts();
    place.original_is_back(&[]);
}

/// The first pass put the database back and stopped at the torrent folders.
#[test]
fn a_roll_back_stopped_after_the_database_keeps_it_and_brings_the_folders() {
    let place = Place::switched(Phase::Switched);
    put_files(&place.data(), &[DATABASE, WAL], ORIGINAL);
    put_files(&place.failed, &[DATABASE], RESTORED);
    put_folders(&place.data(), &FOLDERS, RESTORED);
    put_folders(&place.layout.previous(), &FOLDERS, ORIGINAL);

    place.two_more_starts();
    place.original_is_back(&[WAL]);
}

/// The first pass put the original's journals back beside the restored database and stopped.
#[test]
fn a_roll_back_stopped_after_the_journals_keeps_them() {
    let place = Place::switched(Phase::Switched);
    put_files(&place.failed, &[WAL, SHM], RESTORED);
    put_files(&place.data(), &[WAL, SHM], ORIGINAL);
    put_files(&place.data(), &[DATABASE], RESTORED);
    put_files(&place.layout.previous(), &[DATABASE], ORIGINAL);
    put_folders(&place.data(), &FOLDERS, RESTORED);
    put_folders(&place.layout.previous(), &FOLDERS, ORIGINAL);

    place.two_more_starts();
    place.original_is_back(&[WAL, SHM]);
}

/// The first pass stopped between the two renames of the database, after a switch that never got
/// as far as saying so in its marker.
#[test]
fn a_roll_back_stopped_between_the_databases_renames_brings_the_original() {
    for phase in [Phase::Staged, Phase::Switched] {
        let place = Place::switched(phase);
        put_files(&place.data(), &[WAL], ORIGINAL);
        put_files(&place.failed, &[DATABASE], RESTORED);
        put_files(&place.layout.previous(), &[DATABASE], ORIGINAL);
        put_folders(&place.data(), &FOLDERS, RESTORED);
        put_folders(&place.layout.previous(), &FOLDERS, ORIGINAL);

        place.two_more_starts();
        place.original_is_back(&[WAL]);
    }
}

/// `restore-previous/` of a finished restore could not be removed, and the next restore meets it:
/// what lies there is older than the installation and never takes its place.
#[test]
fn a_leftover_of_a_finished_restore_does_not_replace_the_installation() {
    let place = Place::new();
    put_files(&place.data(), &[DATABASE], ORIGINAL);
    put_folders(&place.data(), &FOLDERS, ORIGINAL);
    prepare(&place.layout.staged());
    put_files(&place.layout.previous(), &[DATABASE], EARLIER);
    place.mark(Phase::Staged);

    place.two_more_starts();
    place.original_is_back(&[]);
}

/// Somebody removed the staging by hand: there is nothing to switch to, and the original keeps
/// its journal.
#[test]
fn a_missing_staging_leaves_the_installation_alone() {
    let place = Place::new();
    put_files(&place.data(), &[DATABASE, WAL], ORIGINAL);
    put_folders(&place.data(), &FOLDERS, ORIGINAL);
    place.mark(Phase::Staged);

    place.two_more_starts();
    place.original_is_back(&[WAL]);
}

/// A switch and its roll-back, neither cut off: the restored state goes to `restore-failed/`, over
/// an earlier failure's, and the next restore switches as the first did.
#[test]
fn a_roll_back_that_is_not_cut_off_leaves_room_for_the_next_restore() {
    let place = Place::new();
    put_files(&place.data(), &[DATABASE, WAL, SHM], ORIGINAL);
    put_folders(&place.data(), &FOLDERS, ORIGINAL);
    // An earlier failure's folder, by the names a version before 1.64 gave.
    put_files(&place.failed, &[DATABASE, WAL], EARLIER);
    fs::write(
        place.failed.join("outcome.json"),
        r#"{"failed_at":"2026-01-01T00:00:00Z","reason":"earlier","archive_name":null}"#,
    )
    .expect("earlier record");

    for round in ["first", "second"] {
        let work = place.data().join(round);
        prepare(&work);
        cutover::stage(&place.layout, &work, &pending(Phase::Staged)).expect("stage");
        let switched = cutover::apply_pending(&place.layout).expect("switch");
        assert!(matches!(switched, Cutover::Switched(_)), "{switched:?}");
        assert_eq!(read(&place.data().join(DATABASE)), RESTORED);
        assert!(!place.data().join(WAL).exists());
        // The restored database was opened, and has a journal of its own.
        put_files(&place.data(), &[WAL], RESTORED);

        let pending = cutover::roll_back(&place.layout, round).expect("roll back");
        assert!(pending.is_some());
        place.original_is_back(&[WAL, SHM]);
        assert!(!place.layout.previous().exists());
        assert_eq!(read(&place.failed.join(DATABASE_PART)), RESTORED);
        assert_eq!(whose(&place.failed, "torrents"), RESTORED);
        let record = cutover::read_failure(&place.layout).expect("record");
        assert_eq!(record.reason, round);
        let started = cutover::apply_pending(&place.layout).expect("start");
        assert_eq!(started, Cutover::Nothing);
        place.original_is_back(&[WAL, SHM]);
    }
}

/// The empty staging went by hand after a finished switch: the marker still says what is live.
#[test]
fn a_finished_switch_is_undone_without_its_empty_staging() {
    let place = Place::switched(Phase::Switched);
    fs::remove_dir(place.layout.staged()).expect("staging");
    put_files(&place.data(), &[DATABASE, WAL], RESTORED);
    put_folders(&place.data(), &FOLDERS, RESTORED);
    put_files(&place.layout.previous(), &[DATABASE, SHM], ORIGINAL);
    put_folders(&place.layout.previous(), &FOLDERS, ORIGINAL);

    place.two_more_starts();
    place.original_is_back(&[SHM]);
}

/// A marker nobody can read, before the switch and in the middle of it.
#[test]
fn an_unreadable_marker_brings_the_original_back() {
    let untouched = Place::new();
    prepare(&untouched.layout.staged());
    put_files(&untouched.data(), &[DATABASE, WAL], ORIGINAL);
    put_folders(&untouched.data(), &FOLDERS, ORIGINAL);
    fs::write(untouched.data().join(MARKER), "{").expect("marker");
    untouched.two_more_starts();
    untouched.original_is_back(&[WAL]);

    let halfway = Place::switched(Phase::Staged);
    put_files(&halfway.data(), &[DATABASE], RESTORED);
    put_files(&halfway.layout.previous(), &[DATABASE, WAL], ORIGINAL);
    put_folders(&halfway.data(), &FOLDERS, ORIGINAL);
    put_folders(&halfway.layout.staged(), &FOLDERS, RESTORED);
    fs::write(halfway.data().join(MARKER), "{").expect("marker");
    halfway.two_more_starts();
    halfway.original_is_back(&[WAL]);
}

/// The record cannot be written, as on a full disk: the roll-back ends all the same.
#[test]
fn a_record_that_cannot_be_written_does_not_stop_the_roll_back() {
    let place = Place::switched(Phase::Switched);
    put_files(&place.data(), &[DATABASE], RESTORED);
    put_folders(&place.data(), &FOLDERS, RESTORED);
    put_files(&place.layout.previous(), &[DATABASE], ORIGINAL);
    put_folders(&place.layout.previous(), &FOLDERS, ORIGINAL);
    // The staging becomes `restore-failed/`, with a folder where the record is written first.
    fs::create_dir(place.layout.staged().join("outcome.json.tmp")).expect("in the way");

    place.two_more_starts();
    place.original_is_back(&[]);
    assert!(cutover::read_failure(&place.layout).is_none());
}

/// Nothing shows whose the live database is, or it is not there at all: the start ends with an
/// error, every time, and every file stays where it is.
#[test]
fn a_state_that_shows_nothing_for_certain_is_left_alone() {
    let lost = Place::switched(Phase::Switched);
    put_files(&lost.data(), &[DATABASE], RESTORED);
    // What a second pass of an older roll-back left: the original is in `restore-failed/`.
    let twice = Place::switched(Phase::Switched);
    put_files(&twice.failed, &[DATABASE], ORIGINAL);
    // The marker is gone, and the only database is the one set aside.
    let unmarked = Place::new();
    put_files(&unmarked.layout.previous(), &[DATABASE], ORIGINAL);

    for place in [&lost, &twice, &unmarked] {
        let before = tree(&place.data());
        for _ in 0..2 {
            cutover::apply_pending(&place.layout).expect_err("no start");
            assert_eq!(tree(&place.data()), before);
        }
    }
}

/// Nobody could sign in to look at it: of a new installation's restore only the reason stays.
#[test]
fn a_new_installation_keeps_nothing_of_a_restore_that_did_not_start() {
    let place = Place::new();
    put_files(&place.data(), &[DATABASE], ORIGINAL);
    put_folders(&place.data(), &FOLDERS, ORIGINAL);
    let prepared = place.data().join("prepared");
    prepare(&prepared);
    let marker = PendingRestore {
        of_new_installation: true,
        ..pending(Phase::Staged)
    };
    cutover::stage(&place.layout, &prepared, &marker).expect("stage");
    cutover::apply_pending(&place.layout).expect("switch");
    cutover::roll_back(&place.layout, "it did not open").expect("roll back");
    place.original_is_back(&[]);
    let left: Vec<_> = fs::read_dir(&place.failed)
        .expect("failed")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(left, ["outcome.json"]);
}
