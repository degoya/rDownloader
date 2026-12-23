//! A roll-back stopped after each of its file operations and met by the next starts
//! (RD-1640-12), without crash points: the states are laid out on disk. The stops of today's
//! roll-back, by crash point, are in `cutover_crash`.

mod roll_back_state;

use std::fs;

use rd_backup::manifest::DATABASE_PART;
use rd_backup::restore::cutover::{self, Phase};
use roll_back_state::{
    CASES, Case, DATABASE, OLD_JOURNALS, ORIGINAL, RESTORED, assert_original, mark, old_roll_back,
    put, tree, write,
};
use tempfile::TempDir;

/// Whether a stop after `steps` operations of the old roll-back leaves a journal beside the
/// restored database that may be either one's, because only one of the two had any.
fn undecided(case: Case, steps: usize) -> bool {
    case.phase == Phase::Switched
        && match (case.original_has_all, case.restored_has_journals) {
            (true, false) => steps == 1 || steps == 2,
            (false, true) => steps <= 1,
            _ => false,
        }
}

/// The roll-back of a version before 1.64, stopped after every single file operation. Two more
/// starts bring the original back; where nothing shows whose a journal is, they refuse and touch
/// nothing. No start ever goes on without the database's content.
#[test]
fn an_old_roll_back_stopped_after_any_file_operation_loses_nothing() {
    for case in CASES {
        for steps in 0.. {
            let directory = TempDir::new().expect("temp");
            let Some(layout) = old_roll_back(&directory, case, steps) else {
                assert!(steps > 3, "{case:?} has only {steps} steps");
                break;
            };
            let at = format!("after {steps} steps");
            let before = tree(layout.data());
            for start in ["first", "second"] {
                match cutover::apply_pending(&layout) {
                    Ok(_) => {
                        assert!(!undecided(case, steps), "{case:?}, {at}: {start} start");
                        let database = fs::read_to_string(layout.data().join(DATABASE));
                        assert!(
                            database.is_ok_and(|content| !content.is_empty()),
                            "{case:?}, {at}: the {start} start would open an empty database"
                        );
                    }
                    Err(error) => {
                        assert!(undecided(case, steps), "{case:?}, {at}: {error:#}");
                        assert_eq!(tree(layout.data()), before, "{case:?}, {at}");
                    }
                }
            }
            if undecided(case, steps) {
                let kept = fs::read_to_string(layout.previous().join(DATABASE)).expect("previous");
                assert_eq!(kept, ORIGINAL);
            } else {
                assert_original(&layout, case, OLD_JOURNALS, &at);
            }
        }
    }
}

/// The stops inside one step of today's roll-back, where no crash point can sit: an earlier
/// failure's folder half removed, the folder of the record just made, the record half written.
#[test]
fn a_stop_inside_the_last_steps_loses_nothing() {
    let case = CASES[0];
    for stop in ["half removed", "folder made", "half written"] {
        let directory = TempDir::new().expect("temp");
        let data = directory.path().join("live");
        let layout = cutover::Layout::new(&data.join(DATABASE));
        put(&data, DATABASE, OLD_JOURNALS, true, ORIGINAL);
        fs::create_dir_all(layout.previous()).expect("previous");
        mark(&layout, Phase::Switched);
        match stop {
            "half removed" => {
                put(&layout.staged(), DATABASE_PART, &[], true, RESTORED);
                put(&layout.failed(), DATABASE, OLD_JOURNALS, false, "earlier");
            }
            "folder made" => {
                put(&layout.staged(), DATABASE_PART, &[], true, RESTORED);
                fs::create_dir_all(layout.failed()).expect("failed");
            }
            _ => {
                put(&layout.failed(), DATABASE_PART, &[], true, RESTORED);
                write(&layout.failed().join("outcome.json.tmp"), b"{\"failed");
            }
        }
        for _ in 0..2 {
            cutover::apply_pending(&layout).expect("start");
            assert_original(&layout, case, OLD_JOURNALS, stop);
        }
        assert!(cutover::read_failure(&layout).is_some(), "{stop}");
        assert!(!layout.marker().exists(), "{stop}");
    }
}
