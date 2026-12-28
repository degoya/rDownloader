//! The installed plugins at a restore's switch and on its way back (RD-1720-05). Without crash
//! points the switch and the roll-back as a whole; with them, a stop at each one.

mod roll_back_state;

use std::fs;
use std::path::Path;

use rd_backup::restore::cutover::{self, Cutover, Layout};
use roll_back_state::{CASES, JOURNALS, assert_original, staged, write};
use tempfile::TempDir;

fn plugin(root: &Path, id: &str, whose: &str) {
    write(
        &root.join(id).join("1.0.0").join("component.wasm"),
        whose.as_bytes(),
    );
}

/// Each plugin below `root` and whose it is.
fn plugins(root: &Path) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .map(|entry| {
            let entry = entry.expect("entry");
            let component = entry.path().join("1.0.0").join("component.wasm");
            (
                entry.file_name().to_string_lossy().into_owned(),
                fs::read_to_string(component).unwrap_or_default(),
            )
        })
        .collect();
    found.sort();
    found
}

fn of(entries: &[(&str, &str)]) -> Vec<(String, String)> {
    entries
        .iter()
        .map(|(id, whose)| ((*id).to_owned(), (*whose).to_owned()))
        .collect()
}

/// Both sides have `shared`; the plugins lie outside the data directory, as `--plugin-root` may
/// put them.
fn prepared(directory: &TempDir) -> Layout {
    let root = directory.path().join("elsewhere");
    let layout = staged(directory, JOURNALS).with_plugins(&root);
    plugin(&root, "mine", "original");
    plugin(&root, "shared", "original");
    let staged = layout.staged().join("plugins");
    plugin(&staged, "shared", "restored");
    plugin(&staged, "theirs", "restored");
    layout
}

const ORIGINAL: &[(&str, &str)] = &[("mine", "original"), ("shared", "original")];
const RESTORED: &[(&str, &str)] = &[("shared", "restored"), ("theirs", "restored")];

fn nothing_set_aside(layout: &Layout) {
    assert!(!layout.data().join("restore-previous-plugins").exists());
}

#[test]
fn a_restore_replaces_the_installed_plugins() {
    let directory = TempDir::new().expect("temp");
    let layout = prepared(&directory);
    let outcome = cutover::apply_pending(&layout).expect("start");
    assert!(matches!(outcome, Cutover::Switched(_)), "{outcome:?}");
    assert_eq!(plugins(layout.plugins()), of(RESTORED));
    cutover::finish(&layout).expect("finish");
    assert_eq!(plugins(layout.plugins()), of(RESTORED));
    nothing_set_aside(&layout);
}

#[test]
fn a_backup_of_an_installation_without_plugins_leaves_none() {
    let directory = TempDir::new().expect("temp");
    let layout = prepared(&directory);
    let staged = layout.staged().join("plugins");
    fs::remove_dir_all(&staged).expect("remove");
    fs::create_dir_all(&staged).expect("empty");
    cutover::apply_pending(&layout).expect("start");
    assert_eq!(plugins(layout.plugins()), of(&[]));
}

#[test]
fn a_backup_that_does_not_know_the_plugins_leaves_them() {
    let directory = TempDir::new().expect("temp");
    let layout = prepared(&directory);
    fs::remove_dir_all(layout.staged().join("plugins")).expect("remove");
    cutover::apply_pending(&layout).expect("start");
    assert_eq!(plugins(layout.plugins()), of(ORIGINAL));
}

#[test]
fn a_roll_back_brings_the_plugins_back() {
    let directory = TempDir::new().expect("temp");
    let layout = prepared(&directory);
    cutover::apply_pending(&layout).expect("start");
    cutover::roll_back(&layout, "it did not open").expect("roll back");
    assert_eq!(plugins(layout.plugins()), of(ORIGINAL));
    assert_original(&layout, CASES[4], JOURNALS, "rolled back");
    nothing_set_aside(&layout);
}

#[cfg(feature = "failpoints")]
mod crash {
    use rd_core::failpoint::FailpointGuard;

    use super::*;

    const SET_ASIDE: &str = "restore.after_plugins_set_aside";
    const REMOVED: &str = "restore.after_restored_plugins_removed";

    fn stop(at: &str, step: impl FnOnce() -> bool) {
        let guard = FailpointGuard::once(at);
        assert!(!step(), "{at} did not stop it");
        assert!(guard.fired(), "{at} was never reached");
    }

    /// The switch alone: `apply_pending` would roll back at once.
    fn switch(layout: &Layout) -> bool {
        let pending = cutover::read_marker(layout).expect("marker").expect("one");
        cutover::switch(layout, &pending).is_ok()
    }

    #[test]
    fn a_switch_stopped_between_the_plugins_is_finished_by_the_next_start() {
        let directory = TempDir::new().expect("temp");
        let layout = prepared(&directory);
        stop(SET_ASIDE, || switch(&layout));
        assert_eq!(plugins(layout.plugins()), of(&[]));
        let outcome = cutover::apply_pending(&layout).expect("start");
        assert!(matches!(outcome, Cutover::Switched(_)), "{outcome:?}");
        assert_eq!(plugins(layout.plugins()), of(RESTORED));
        cutover::roll_back(&layout, "it did not open").expect("roll back");
        assert_eq!(plugins(layout.plugins()), of(ORIGINAL));
    }

    #[test]
    fn a_switch_stopped_between_the_plugins_can_be_rolled_back() {
        let directory = TempDir::new().expect("temp");
        let layout = prepared(&directory);
        stop(SET_ASIDE, || switch(&layout));
        cutover::roll_back(&layout, "the switch failed").expect("roll back");
        assert_eq!(plugins(layout.plugins()), of(ORIGINAL));
        nothing_set_aside(&layout);
    }

    #[test]
    fn a_roll_back_stopped_between_the_plugins_is_finished_by_the_next_starts() {
        let directory = TempDir::new().expect("temp");
        let layout = prepared(&directory);
        cutover::apply_pending(&layout).expect("start");
        stop(REMOVED, || cutover::roll_back(&layout, "stopped").is_ok());
        assert_eq!(plugins(layout.plugins()), of(&[]));
        for _ in 0..2 {
            cutover::apply_pending(&layout).expect("start");
        }
        assert_eq!(plugins(layout.plugins()), of(ORIGINAL));
        assert_original(&layout, CASES[4], JOURNALS, "after the stop");
        nothing_set_aside(&layout);
    }
}
