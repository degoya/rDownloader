//! `update.after_previous_set_aside`, `update.after_new_placed` and `update.before_health_check`
//! (RD-180-02, recovery matrix): the portable switch stops after an old entry went aside, after a
//! new one took its place, and after the switch was recorded but before anyone proved the new
//! version. The next start never runs a mix of both versions. `update.after_leftover_set_aside`:
//! the stage stops after a leftover of the update before went into the trash; nothing live
//! changed, and the next update goes on from there. `update.after_database_set_aside`
//! (RD-1640-13): the way back stops with no database in its place; the next start puts the copy
//! there and keeps the one that was moved. `update.before_database_copy_synced`: the copy is not
//! written to its end, as on a full disk. `update.after_restore_recorded` (RD-1650-26): the way
//! back is recorded and the previous version runs; the next start keeps what it wrote.
#![cfg(feature = "failpoints")]

use std::fs;
use std::path::{Path, PathBuf};

use rd_core::failpoint::FailpointGuard;
use rd_update::InstallKind;
use rd_update::install::recover::{Recovery, confirm_started, recover_at_start};
use rd_update::install::{Journal, Phase, Plan, portable, steps};
use sha2::{Digest, Sha256};

const OLD: &str = "1.0.0";
const NEW: &str = "2.0.0";
const ENTRIES: [(&str, &str, &str); 3] = [
    ("README.md", "old readme", "new readme"),
    ("VERSION.txt", OLD, NEW),
    ("rdownloader", "old program", "new program"),
];

struct Installation {
    _root: tempfile::TempDir,
    install: PathBuf,
    data: PathBuf,
    journal: Journal,
}

fn installation() -> Installation {
    let mut installation = prepared();
    portable::stage(&mut installation.journal).expect("stage");
    installation
}

/// The installation with its journal written, not yet staged.
fn prepared() -> Installation {
    let root = tempfile::tempdir().expect("tempdir");
    let install = root.path().join("install");
    let data = install.join("data");
    fs::create_dir_all(data.join("pre-update")).expect("data");
    fs::write(data.join("rdownloader.sqlite3"), "live database").expect("database");
    fs::write(
        data.join("pre-update").join("copy.sqlite3"),
        "database before the update",
    )
    .expect("copy");
    let artifact = root.path().join("rdownloader-linux-x86_64.tar.gz");
    {
        let file = fs::File::create(&artifact).expect("archive");
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
            file,
            flate2::Compression::fast(),
        ));
        for (name, old, new) in ENTRIES {
            fs::write(install.join(name), old).expect("old entry");
            let mut header = tar::Header::new_gnu();
            header.set_size(new.len() as u64);
            header.set_mode(0o755);
            builder
                .append_data(&mut header, name, new.as_bytes())
                .expect("new entry");
        }
        builder.into_inner().expect("tar").finish().expect("gzip");
    }
    let bytes = fs::read(&artifact).expect("artifact");
    let mut journal = Journal::begin(Plan {
        kind: InstallKind::Portable,
        from_version: OLD.to_owned(),
        target_version: NEW.to_owned(),
        sha256: hex::encode(Sha256::digest(&bytes)),
        size: bytes.len() as u64,
        artifact,
        install_dir: install.clone(),
        executable: "rdownloader".to_owned(),
        data_dir: data.clone(),
        database: data.join("rdownloader.sqlite3"),
        database_copy: Some(data.join("pre-update").join("copy.sqlite3")),
        service_pid: 1,
        service_args: vec!["serve".to_owned()],
        service_cwd: install.clone(),
        health_timeout_secs: 90,
        previous_installer: None,
        previous_installer_sha256: None,
    });
    journal.write().expect("journal");
    Installation {
        _root: root,
        install,
        data,
        journal,
    }
}

impl Installation {
    fn contents(&self) -> Vec<String> {
        ENTRIES
            .iter()
            .map(|(name, _, _)| fs::read_to_string(self.install.join(name)).unwrap_or_default())
            .collect()
    }

    fn assert_version(&self, old: bool) {
        let expected: Vec<String> = ENTRIES
            .iter()
            .map(|(_, before, after)| (if old { before } else { after }).to_string())
            .collect();
        assert_eq!(self.contents(), expected);
    }

    fn executable(&self) -> PathBuf {
        self.install.join("rdownloader")
    }

    fn phase(&self) -> Phase {
        Journal::read(&self.data)
            .expect("journal")
            .expect("written")
            .phase
    }
}

fn crash_in_switch(point: &str) -> Installation {
    let mut installation = installation();
    let guard = FailpointGuard::once(point);
    assert!(portable::switch(&mut installation.journal).is_err());
    assert!(guard.fired(), "{point} was never reached");
    installation
}

fn database(data: &Path) -> String {
    fs::read_to_string(data.join("rdownloader.sqlite3")).expect("database")
}

#[test]
fn a_switch_stopped_after_an_entry_went_aside_is_taken_back_by_the_next_start() {
    let installation = crash_in_switch("update.after_previous_set_aside");
    assert_eq!(installation.phase(), Phase::Switching);
    // Whichever program the next start runs, the files end as the old version.
    let outcome =
        recover_at_start(&installation.data, &installation.executable(), OLD).expect("start");
    assert_eq!(outcome, Recovery::Continue);
    installation.assert_version(true);
    assert_eq!(installation.phase(), Phase::RolledBack);
    assert_eq!(database(&installation.data), "live database");
}

#[test]
fn a_switch_stopped_after_a_new_entry_took_its_place_is_taken_back_by_the_next_start() {
    let installation = crash_in_switch("update.after_new_placed");
    assert_eq!(installation.phase(), Phase::Switching);
    // The first entry is new, the rest old: a mix no start may run.
    assert_eq!(installation.contents(), ["new readme", OLD, "old program"]);
    let outcome =
        recover_at_start(&installation.data, &installation.executable(), NEW).expect("start");
    assert_eq!(outcome, Recovery::Restart(installation.executable()));
    installation.assert_version(true);
    assert!(!installation.install.join(".previous").exists());
    assert_eq!(database(&installation.data), "live database");
}

#[test]
fn a_switch_recorded_but_never_proven_is_proven_by_a_start_that_answers() {
    let installation = crash_in_switch("update.before_health_check");
    assert_eq!(installation.phase(), Phase::Switched);
    installation.assert_version(false);
    let outcome =
        recover_at_start(&installation.data, &installation.executable(), NEW).expect("start");
    assert_eq!(outcome, Recovery::Continue);
    assert!(confirm_started(&installation.data, NEW).expect("confirm"));
    assert_eq!(installation.phase(), Phase::Verified);
    installation.assert_version(false);
}

#[test]
fn a_switch_recorded_but_never_proven_is_taken_back_when_its_start_never_answered() {
    let installation = crash_in_switch("update.before_health_check");
    recover_at_start(&installation.data, &installation.executable(), NEW).expect("first");
    let outcome =
        recover_at_start(&installation.data, &installation.executable(), NEW).expect("second");
    assert_eq!(outcome, Recovery::Restart(installation.executable()));
    installation.assert_version(true);
    assert_eq!(installation.phase(), Phase::RolledBack);
    // The new version ran and may have migrated: the copy from before the update is back.
    assert_eq!(database(&installation.data), "database before the update");
}

#[test]
fn a_stage_stopped_after_a_leftover_went_into_the_trash_changes_nothing_live() {
    let mut installation = prepared();
    // The update before left its `.previous/`, with the program a capture agent may still run.
    let previous = installation.install.join(".previous");
    fs::create_dir_all(&previous).expect("previous");
    fs::write(previous.join("rdownloader-capture"), "older agent").expect("leftover");
    let guard = FailpointGuard::once("update.after_leftover_set_aside");
    assert!(portable::stage(&mut installation.journal).is_err());
    assert!(
        guard.fired(),
        "update.after_leftover_set_aside was never reached"
    );
    drop(guard);
    installation.assert_version(true);
    assert!(!previous.exists(), "the leftover is in the trash");
    let trash = installation.install.join(".trash");
    assert!(trash.is_dir());

    // The next start records the update as failed and leaves the program as it was.
    let outcome =
        recover_at_start(&installation.data, &installation.executable(), OLD).expect("start");
    assert_eq!(outcome, Recovery::Continue);
    assert_eq!(installation.phase(), Phase::Failed);
    installation.assert_version(true);
    assert_eq!(database(&installation.data), "live database");

    // The update offered again goes through, and the trash is gone with it.
    let mut again = Journal::begin(installation.journal.plan.clone());
    again.write().expect("journal");
    portable::stage(&mut again).expect("stage again");
    portable::switch(&mut again).expect("switch");
    installation.assert_version(false);
    assert!(!trash.exists());
}

#[test]
fn a_roll_back_stopped_without_a_database_in_place_is_finished_by_the_next_start() {
    let mut installation = installation();
    portable::switch(&mut installation.journal).expect("switch");
    installation.journal.new_started = true;
    installation
        .journal
        .advance(Phase::RollingBack)
        .expect("rolling back");
    portable::roll_back(&installation.journal).expect("the program files");
    let guard = FailpointGuard::once("update.after_database_set_aside");
    assert!(steps::restore_database(&installation.journal.plan).is_err());
    assert!(
        guard.fired(),
        "update.after_database_set_aside was never reached"
    );
    drop(guard);
    let live = installation.data.join("rdownloader.sqlite3");
    assert!(!live.exists(), "the stop is between the two moves");

    let outcome =
        recover_at_start(&installation.data, &installation.executable(), OLD).expect("start");
    assert_eq!(outcome, Recovery::Continue);
    installation.assert_version(true);
    assert_eq!(installation.phase(), Phase::RolledBack);
    assert_eq!(database(&installation.data), "database before the update");
    assert_eq!(
        database(&installation.data.join("update").join("replaced-database")),
        "live database"
    );
    assert!(
        !installation
            .data
            .join("rdownloader.sqlite3.restoring")
            .exists()
    );
}

#[test]
fn a_roll_back_whose_copy_cannot_be_written_leaves_the_database_in_its_place() {
    let mut installation = installation();
    portable::switch(&mut installation.journal).expect("switch");
    let wal = installation.data.join("rdownloader.sqlite3-wal");
    fs::write(&wal, "live journal").expect("journal file");
    let guard = FailpointGuard::once("update.before_database_copy_synced");
    assert!(steps::restore_database(&installation.journal.plan).is_err());
    assert!(
        guard.fired(),
        "update.before_database_copy_synced was never reached"
    );
    drop(guard);
    assert_eq!(database(&installation.data), "live database");
    assert_eq!(
        fs::read_to_string(&wal).expect("journal file"),
        "live journal"
    );
    assert!(
        !installation
            .data
            .join("rdownloader.sqlite3.restoring")
            .exists()
    );
    assert!(steps::restore_database(&installation.journal.plan).expect("again"));
    assert_eq!(database(&installation.data), "database before the update");
}

#[test]
fn a_recorded_way_back_keeps_what_the_previous_version_wrote_before_the_next_start() {
    let mut installation = installation();
    portable::switch(&mut installation.journal).expect("switch");
    installation.journal.new_started = true;
    installation.journal.reason = Some("update.health_timeout".to_owned());
    installation
        .journal
        .advance(Phase::RollingBack)
        .expect("rolling back");
    portable::roll_back(&installation.journal).expect("the program files");
    let guard = FailpointGuard::once("update.after_restore_recorded");
    assert!(steps::finish_way_back(&mut installation.journal).is_err());
    assert!(
        guard.fired(),
        "update.after_restore_recorded was never reached"
    );
    drop(guard);
    assert_eq!(database(&installation.data), "database before the update");
    assert_eq!(installation.phase(), Phase::RollingBack);

    // The previous version ran on it, and its updater was gone before it could say so.
    let wal = installation.data.join("rdownloader.sqlite3-wal");
    fs::write(
        installation.data.join("rdownloader.sqlite3"),
        "written since",
    )
    .expect("database");
    fs::write(&wal, "its journal").expect("journal file");
    for _ in 0..2 {
        let outcome =
            recover_at_start(&installation.data, &installation.executable(), OLD).expect("start");
        assert_eq!(outcome, Recovery::Continue);
        assert_eq!(database(&installation.data), "written since");
        assert_eq!(
            fs::read_to_string(&wal).expect("journal file"),
            "its journal"
        );
        installation.assert_version(true);
        assert_eq!(installation.phase(), Phase::RolledBack);
    }
    let journal = Journal::read(&installation.data)
        .expect("journal")
        .expect("written");
    assert_eq!(journal.reason.as_deref(), Some("update.health_timeout"));
}
