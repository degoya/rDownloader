use super::*;
use crate::install::fixture::{Fixture, NEW, OLD};
use crate::install::{UpdaterLock, portable, steps};

#[test]
fn a_start_without_a_journal_just_starts() {
    let directory = tempfile::tempdir().expect("tempdir");
    let executable = directory.path().join("rdownloader");
    assert_eq!(
        recover_at_start(directory.path(), &executable, OLD).expect("start"),
        Recovery::Continue
    );
}

#[test]
fn an_updater_that_ended_before_changing_anything_leaves_a_failed_record() {
    let fixture = Fixture::tar();
    let outcome = recover_at_start(&fixture.data, &fixture.executable(), OLD).expect("start");
    assert_eq!(outcome, Recovery::Continue);
    let journal = fixture.stored();
    assert_eq!(journal.phase, Phase::Failed);
    assert_eq!(journal.reason.as_deref(), Some("update.interrupted"));
    fixture.assert_old();
}

#[test]
fn a_half_switch_is_taken_back_and_the_new_program_restarts_as_the_old_one() {
    let mut fixture = Fixture::tar();
    portable::stage(&mut fixture.journal).expect("stage");
    let previous = fixture.journal.previous_dir();
    std::fs::create_dir_all(&previous).expect("previous");
    let executable = fixture.journal.plan.executable.clone();
    std::fs::rename(
        fixture.install.join(&executable),
        previous.join(&executable),
    )
    .expect("aside");
    std::fs::rename(
        fixture.journal.staged_dir().join(&executable),
        fixture.install.join(&executable),
    )
    .expect("place");
    fixture
        .journal
        .advance(Phase::Switching)
        .expect("switching");

    // The new program was started by hand while the old files are half replaced.
    let outcome = recover_at_start(&fixture.data, &fixture.executable(), NEW).expect("start");
    assert_eq!(outcome, Recovery::Restart(fixture.executable()));
    fixture.assert_old();
    let journal = fixture.stored();
    assert_eq!(journal.phase, Phase::RolledBack);
    assert_eq!(journal.reason.as_deref(), Some("update.interrupted"));
    // The new version never ran: the live database stays.
    assert_eq!(
        std::fs::read_to_string(fixture.data.join("rdownloader.sqlite3")).expect("database"),
        "live database"
    );
}

#[test]
fn the_old_program_taking_back_a_half_switch_just_goes_on() {
    let mut fixture = Fixture::zip();
    portable::stage(&mut fixture.journal).expect("stage");
    fixture
        .journal
        .advance(Phase::Switching)
        .expect("switching");
    let outcome = recover_at_start(&fixture.data, &fixture.executable(), OLD).expect("start");
    assert_eq!(outcome, Recovery::Continue);
    fixture.assert_old();
}

#[test]
fn an_unproven_switch_is_proven_by_the_first_start_that_answers() {
    let mut fixture = Fixture::tar();
    portable::stage(&mut fixture.journal).expect("stage");
    portable::switch(&mut fixture.journal).expect("switch");
    let outcome = recover_at_start(&fixture.data, &fixture.executable(), NEW).expect("start");
    assert_eq!(outcome, Recovery::Continue);
    assert_eq!(fixture.stored().start_attempts, 1);
    assert!(confirm_started(&fixture.data, NEW).expect("confirm"));
    assert_eq!(fixture.stored().phase, Phase::Verified);
    fixture.assert_new();

    // The next start of the proven version removes what the update left.
    recover_at_start(&fixture.data, &fixture.executable(), NEW).expect("next start");
    assert!(!fixture.journal.previous_dir().exists());
    assert!(!fixture.journal.staged_dir().exists());
    assert!(fixture.stored().cleaned);
    assert_eq!(fixture.read("VERSION.txt").as_deref(), Some(NEW));
}

#[test]
fn every_start_after_an_update_sweeps_the_trash() {
    let mut fixture = Fixture::tar();
    portable::stage(&mut fixture.journal).expect("stage");
    portable::switch(&mut fixture.journal).expect("switch");
    fixture.journal.advance(Phase::Verified).expect("verified");
    recover_at_start(&fixture.data, &fixture.executable(), NEW).expect("start");
    assert!(fixture.stored().cleaned);
    // What a program still running from it kept at that start, released since.
    let trash = crate::install::trash::trash_dir(&fixture.install);
    crate::install::fixture::write(
        &trash
            .join("20261002T120000.000000000Z-0")
            .join(".previous")
            .join("rdownloader-capture"),
        "the agent of an older version",
    );
    recover_at_start(&fixture.data, &fixture.executable(), NEW).expect("a later start");
    assert!(!trash.exists());
    assert_eq!(fixture.read("VERSION.txt").as_deref(), Some(NEW));
}

#[test]
fn an_unproven_switch_whose_first_start_never_answered_is_taken_back_with_the_database() {
    let mut fixture = Fixture::tar();
    portable::stage(&mut fixture.journal).expect("stage");
    portable::switch(&mut fixture.journal).expect("switch");
    recover_at_start(&fixture.data, &fixture.executable(), NEW).expect("first start");
    // That start ended before it answered; the next one takes the update back.
    let outcome = recover_at_start(&fixture.data, &fixture.executable(), NEW).expect("second");
    assert_eq!(outcome, Recovery::Restart(fixture.executable()));
    fixture.assert_old();
    let journal = fixture.stored();
    assert_eq!(journal.phase, Phase::RolledBack);
    assert_eq!(journal.reason.as_deref(), Some("update.not_confirmed"));
    assert_eq!(
        std::fs::read_to_string(fixture.data.join("rdownloader.sqlite3")).expect("database"),
        "database before the update"
    );
}

#[test]
fn nothing_is_touched_while_the_updater_runs() {
    let mut fixture = Fixture::tar();
    portable::stage(&mut fixture.journal).expect("stage");
    portable::switch(&mut fixture.journal).expect("switch");
    let _lock = UpdaterLock::acquire(&fixture.data)
        .expect("lock")
        .expect("free");
    assert!(crate::install::updater_running(&fixture.data));
    for _ in 0..3 {
        let outcome = recover_at_start(&fixture.data, &fixture.executable(), NEW).expect("start");
        assert_eq!(outcome, Recovery::Continue);
    }
    assert!(!confirm_started(&fixture.data, NEW).expect("confirm"));
    let journal = fixture.stored();
    assert_eq!(journal.phase, Phase::Switched);
    assert_eq!(journal.start_attempts, 0);
}

#[test]
fn another_program_sharing_the_data_leaves_the_update_alone() {
    let fixture = Fixture::tar();
    let elsewhere = fixture.data.join("elsewhere").join("rdownloader");
    let outcome = recover_at_start(&fixture.data, &elsewhere, OLD).expect("start");
    assert_eq!(outcome, Recovery::Continue);
    assert_eq!(fixture.stored().phase, Phase::Handed);
}

#[test]
fn an_installer_interrupted_mid_run_is_read_from_the_version_that_starts() {
    let mut fixture = Fixture::zip();
    fixture.journal.plan.kind = InstallKind::Msi;
    fixture
        .journal
        .advance(Phase::Switching)
        .expect("switching");
    recover_at_start(&fixture.data, &fixture.executable(), NEW).expect("start");
    let journal = fixture.stored();
    assert_eq!(journal.phase, Phase::Switched);
    assert!(confirm_started(&fixture.data, NEW).expect("confirm"));

    let mut other = Fixture::zip();
    other.journal.plan.kind = InstallKind::Msi;
    other.journal.advance(Phase::Switching).expect("switching");
    recover_at_start(&other.data, &other.executable(), OLD).expect("start");
    let journal = other.stored();
    assert_eq!(journal.phase, Phase::Failed);
    assert_eq!(journal.reason.as_deref(), Some("update.interrupted"));
}

#[test]
fn a_failed_roll_back_keeps_the_files_the_manual_recovery_needs() {
    let mut fixture = Fixture::tar();
    portable::stage(&mut fixture.journal).expect("stage");
    portable::switch(&mut fixture.journal).expect("switch");
    fixture
        .journal
        .end(Phase::Failed, "update.rollback_failed", "the test says so")
        .expect("end");
    recover_at_start(&fixture.data, &fixture.executable(), NEW).expect("start");
    assert!(fixture.journal.previous_dir().exists());
    assert!(!fixture.stored().cleaned);
}

/// RD-1240-34: the copies before an update thin out only behind a proven one.
#[test]
fn only_a_proven_update_lets_its_backups_thin_out() {
    let empty = tempfile::tempdir().expect("tempdir");
    assert!(update_proven(empty.path(), OLD), "nothing recorded");

    let mut fixture = Fixture::tar();
    assert!(
        !update_proven(&fixture.data, NEW),
        "handed, not switched yet"
    );
    portable::stage(&mut fixture.journal).expect("stage");
    portable::switch(&mut fixture.journal).expect("switch");
    assert!(
        !update_proven(&fixture.data, NEW),
        "switched, waiting for its proof"
    );
    {
        let _lock = UpdaterLock::acquire(&fixture.data)
            .expect("lock")
            .expect("free");
        fixture.journal.advance(Phase::Verified).expect("verified");
        assert!(!update_proven(&fixture.data, NEW), "the updater still runs");
    }
    assert!(update_proven(&fixture.data, NEW));
    assert!(
        !update_proven(&fixture.data, OLD),
        "proven for another version than the one running"
    );

    let mut failed = Fixture::tar();
    failed
        .journal
        .end(Phase::Failed, "update.interrupted", "the test says so")
        .expect("end");
    assert!(
        !update_proven(&failed.data, NEW),
        "a failed update keeps everything"
    );
    let mut rolled_back = Fixture::tar();
    rolled_back
        .journal
        .end(
            Phase::RolledBack,
            "update.not_confirmed",
            "the test says so",
        )
        .expect("end");
    assert!(!update_proven(&rolled_back.data, OLD));
}

/// A way back whose files and database are in place and recorded as such, as the updater leaves
/// it right before it starts the previous version (RD-1650-26).
fn restored(fixture: &mut Fixture) {
    begun(fixture);
    portable::roll_back(&fixture.journal).expect("the program files");
    assert!(steps::restore_database(&fixture.journal.plan).expect("the database"));
    let path = Journal::path(&fixture.data);
    let mut journal: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("journal")).expect("json");
    journal["restored"] = true.into();
    std::fs::write(&path, serde_json::to_vec(&journal).expect("json")).expect("journal");
}

/// The new version was started and given up; nothing is taken back yet.
fn begun(fixture: &mut Fixture) {
    portable::stage(&mut fixture.journal).expect("stage");
    portable::switch(&mut fixture.journal).expect("switch");
    fixture.journal.new_started = true;
    fixture.journal.reason = Some("update.health_timeout".to_owned());
    fixture
        .journal
        .advance(Phase::RollingBack)
        .expect("rolling back");
}

#[test]
fn what_the_previous_version_wrote_since_the_way_back_stays() {
    let mut fixture = Fixture::tar();
    restored(&mut fixture);
    // The updater started the previous version and ended before it could say so.
    let database = fixture.data.join("rdownloader.sqlite3");
    let wal = fixture.data.join("rdownloader.sqlite3-wal");
    std::fs::write(&database, "written since").expect("database");
    std::fs::write(&wal, "its journal").expect("journal file");

    let outcome = recover_at_start(&fixture.data, &fixture.executable(), OLD).expect("start");
    assert_eq!(outcome, Recovery::Continue);
    assert_eq!(
        std::fs::read_to_string(&database).expect("database"),
        "written since"
    );
    assert_eq!(
        std::fs::read_to_string(&wal).expect("journal file"),
        "its journal"
    );
    fixture.assert_old();
    let journal = fixture.stored();
    assert_eq!(journal.phase, Phase::RolledBack);
    assert_eq!(journal.reason.as_deref(), Some("update.health_timeout"));
}

#[test]
fn the_previous_version_that_answers_ends_a_way_back_whose_updater_is_gone() {
    let mut fixture = Fixture::tar();
    restored(&mut fixture);
    {
        let _lock = UpdaterLock::acquire(&fixture.data)
            .expect("lock")
            .expect("free");
        assert!(!confirm_started(&fixture.data, OLD).expect("the updater decides"));
    }
    assert!(confirm_started(&fixture.data, OLD).expect("confirm"));
    let journal = fixture.stored();
    assert_eq!(journal.phase, Phase::RolledBack);
    assert_eq!(journal.reason.as_deref(), Some("update.health_timeout"));
}

/// The updater ended after it gave the new version up and before it stopped it: the version that
/// answers after all keeps running, and no later start puts the older database over its own.
#[test]
fn a_new_version_that_answers_after_its_updater_gave_up_and_ended_is_proven() {
    let mut fixture = Fixture::tar();
    begun(&mut fixture);
    assert!(!confirm_started(&fixture.data, OLD).expect("not this version's to prove"));
    assert!(confirm_started(&fixture.data, NEW).expect("confirm"));
    let journal = fixture.stored();
    assert_eq!(journal.phase, Phase::Verified);
    assert_eq!(journal.reason, None);
    fixture.assert_new();
}
