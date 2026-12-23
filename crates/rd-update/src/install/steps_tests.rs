//! Putting the database copy back (RD-1640-13): a database stays in its place whatever fails, and
//! a second pass after a stop at any step ends the same way.

use super::*;
use crate::install::fixture::{Fixture, write};

const NAME: &str = "rdownloader.sqlite3";

fn live(fixture: &Fixture, suffix: &str) -> PathBuf {
    fixture.data.join(format!("{NAME}{suffix}"))
}

fn aside(fixture: &Fixture, suffix: &str) -> PathBuf {
    fixture
        .data
        .join("update")
        .join("replaced-database")
        .join(format!("{NAME}{suffix}"))
}

fn text(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

/// The copy, in place, and the replaced files, aside; nothing half-written left.
fn assert_restored(fixture: &Fixture) {
    assert_eq!(
        text(&live(fixture, "")).as_deref(),
        Some("database before the update")
    );
    assert!(!live(fixture, "-wal").exists());
    assert!(!live(fixture, ".restoring").exists());
    assert_eq!(text(&aside(fixture, "")).as_deref(), Some("live database"));
    assert_eq!(
        text(&aside(fixture, "-wal")).as_deref(),
        Some("live journal")
    );
}

/// The likely case is a full disk; a copy that cannot be read fails at the same step.
#[cfg(unix)]
#[test]
fn a_copy_that_fails_leaves_the_live_database_in_place() {
    use std::os::unix::fs::PermissionsExt as _;

    let fixture = Fixture::tar();
    let copy = fixture
        .journal
        .plan
        .database_copy
        .clone()
        .expect("the plan has a copy");
    fs::set_permissions(&copy, fs::Permissions::from_mode(0o000)).expect("lock");
    if fs::read(&copy).is_ok() {
        eprintln!("permissions do not hold for this user; nothing to prove");
        return;
    }
    assert!(restore_database(&fixture.journal.plan).is_err());
    assert_eq!(text(&live(&fixture, "")).as_deref(), Some("live database"));
    assert_eq!(
        text(&live(&fixture, "-wal")).as_deref(),
        Some("live journal")
    );
    assert!(!live(&fixture, ".restoring").exists());

    // Readable again: the same call puts it back.
    fs::set_permissions(&copy, fs::Permissions::from_mode(0o600)).expect("unlock");
    assert!(restore_database(&fixture.journal.plan).expect("restore"));
    assert_restored(&fixture);
}

#[test]
fn a_leftover_under_the_temporary_name_is_replaced() {
    let fixture = Fixture::tar();
    write(&live(&fixture, ".restoring").join("inner"), "in the way");
    assert!(restore_database(&fixture.journal.plan).expect("restore"));
    assert_restored(&fixture);
}

/// Creates the folder the live files go to and moves the first `count` of them there.
fn moved_aside(fixture: &Fixture, count: usize) {
    fs::create_dir_all(aside(fixture, "").parent().expect("folder")).expect("aside");
    for suffix in ["", "-wal", "-shm"].into_iter().take(count) {
        fs::rename(live(fixture, suffix), aside(fixture, suffix)).expect("move");
    }
}

/// An installation whose first pass left what `stop` makes of it; the second pass ends it with
/// the copy in place, the replaced database whole and the credentials as they were.
fn second_pass_after(stop: impl FnOnce(&Fixture)) {
    let fixture = Fixture::tar();
    let credential = fixture.data.join("secrets").join("entry.secret");
    write(&credential, "sealed");
    write(&live(&fixture, "-shm"), "live index");
    stop(&fixture);
    assert!(restore_database(&fixture.journal.plan).expect("second pass"));
    assert_restored(&fixture);
    assert!(!live(&fixture, "-shm").exists());
    assert_eq!(text(&credential).as_deref(), Some("sealed"));
}

const COPY: &str = "database before the update";

#[test]
fn stopped_while_the_copy_is_written() {
    second_pass_after(|fixture| write(&live(fixture, ".restoring"), "database be"));
}

#[test]
fn stopped_after_the_copy_was_written() {
    second_pass_after(|fixture| write(&live(fixture, ".restoring"), COPY));
}

#[test]
fn stopped_while_an_older_replaced_database_is_cleared_away() {
    second_pass_after(|fixture| {
        write(&live(fixture, ".restoring"), COPY);
        write(&aside(fixture, "-wal"), "from an earlier update");
    });
}

#[test]
fn stopped_after_the_folder_aside_was_created() {
    second_pass_after(|fixture| {
        write(&live(fixture, ".restoring"), COPY);
        moved_aside(fixture, 0);
    });
}

#[test]
fn stopped_after_the_database_was_moved_aside() {
    second_pass_after(|fixture| {
        write(&live(fixture, ".restoring"), COPY);
        moved_aside(fixture, 1);
    });
}

#[test]
fn stopped_after_the_journal_file_was_moved_aside() {
    second_pass_after(|fixture| {
        write(&live(fixture, ".restoring"), COPY);
        moved_aside(fixture, 2);
    });
}

#[test]
fn stopped_before_the_copy_takes_its_place() {
    second_pass_after(|fixture| {
        write(&live(fixture, ".restoring"), COPY);
        moved_aside(fixture, 3);
    });
}

/// Everything was done but the update's journal does not say so yet: the copy in its place is
/// not mistaken for the database to replace.
#[test]
fn stopped_after_the_copy_took_its_place() {
    second_pass_after(|fixture| {
        moved_aside(fixture, 3);
        write(&live(fixture, ""), COPY);
    });
}

/// The first pass stopped with no database in place and the second one cannot copy: the
/// replaced database is the only one of the two that is left to read, and it stays.
#[cfg(unix)]
#[test]
fn a_second_pass_that_cannot_copy_keeps_the_database_aside() {
    use std::os::unix::fs::PermissionsExt as _;

    let fixture = Fixture::tar();
    write(&live(&fixture, "-shm"), "live index");
    moved_aside(&fixture, 3);
    let copy = fixture.data.join("pre-update").join("copy.sqlite3");
    fs::set_permissions(&copy, fs::Permissions::from_mode(0o000)).expect("lock");
    if fs::read(&copy).is_ok() {
        eprintln!("permissions do not hold for this user; nothing to prove");
        return;
    }
    assert!(restore_database(&fixture.journal.plan).is_err());
    assert_eq!(text(&aside(&fixture, "")).as_deref(), Some("live database"));
    assert_eq!(
        text(&aside(&fixture, "-wal")).as_deref(),
        Some("live journal")
    );
}

/// What an earlier update left aside is not mixed with the files of this one.
#[test]
fn an_older_replaced_database_gives_way_to_the_live_one() {
    let fixture = Fixture::tar();
    write(&aside(&fixture, ""), "from an earlier update");
    write(&aside(&fixture, "-shm"), "from an earlier update");
    assert!(restore_database(&fixture.journal.plan).expect("restore"));
    assert_restored(&fixture);
    assert!(!aside(&fixture, "-shm").exists());
}
