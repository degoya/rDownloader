//! What the history of the updates writes down (RD-1790-02).

use rd_core::Timestamp;

use super::{Ended, History, KEPT, Outcome};
use crate::helper::{Run, RunState};

fn at(minute: i64) -> Timestamp {
    Timestamp::from_unix_seconds(1_800_000_000 + minute * 60).expect("time")
}

fn run(state: RunState, reason: Option<&'static str>, started: i64, ended: i64) -> Option<Ended> {
    Ended::of_helper(&Run {
        id: format!("{started:032x}"),
        state,
        reason,
        from: "1.78.0".to_owned(),
        target: "1.79.0".to_owned(),
        started: at(started),
        at: at(ended),
    })
}

/// `from to outcome reason` of every line, the newest first.
fn lines(history: &History) -> Vec<String> {
    history
        .newest_first()
        .map(|entry| {
            let reason = entry.reason.as_deref().unwrap_or("-");
            format!(
                "{} {} {} {reason}",
                entry.from,
                entry.to,
                entry.outcome.as_str()
            )
        })
        .collect()
}

#[test]
fn a_changed_version_is_written_down_once_whoever_changed_it() {
    let mut history = History::default();
    history.record("1.78.0", at(0), None);
    assert!(lines(&history).is_empty(), "the first start is no update");
    history.record("1.79.0", at(1), None);
    history.record("1.79.0", at(2), None);
    history.record("1.78.0", at(3), None);
    assert_eq!(
        lines(&history),
        ["1.79.0 1.78.0 older_version -", "1.78.0 1.79.0 done -"]
    );
}

/// The new version starts, is seen, does not prove itself, and the old one comes back: one line.
#[test]
fn an_update_taken_back_is_one_line_with_its_reason() {
    let reason = Some("update.helper_not_healthy");
    let mut history = History::default();
    history.record("1.78.0", at(0), None);
    history.record("1.79.0", at(11), run(RunState::Running, None, 10, 11));
    history.record("1.78.0", at(21), run(RunState::RollingBack, None, 10, 20));
    assert_eq!(lines(&history).len(), 2, "not ended yet");
    for _ in 0..2 {
        history.record("1.78.0", at(30), run(RunState::RolledBack, reason, 10, 22));
        assert_eq!(
            lines(&history),
            ["1.78.0 1.79.0 rolled_back update.helper_not_healthy"]
        );
    }
}

/// A large database: given up first, done after all.
#[test]
fn an_update_that_proved_itself_late_is_done() {
    let mut history = History::default();
    history.record("1.78.0", at(0), None);
    let slow = Some("update.helper_schema_changed");
    history.record("1.79.0", at(21), run(RunState::Failed, slow, 10, 21));
    assert_eq!(
        lines(&history),
        ["1.78.0 1.79.0 failed update.helper_schema_changed"]
    );
    history.record("1.79.0", at(40), run(RunState::Done, None, 10, 35));
    assert_eq!(lines(&history), ["1.78.0 1.79.0 done -"]);
}

/// Somebody did by hand, an hour later, what the helper could not do.
#[test]
fn a_change_after_the_update_ended_stays() {
    let mut history = History::default();
    history.record("1.78.0", at(0), None);
    let pull = Some("update.helper_pull_failed");
    history.record("1.78.0", at(12), run(RunState::Failed, pull, 10, 11));
    history.record("1.79.0", at(70), run(RunState::Failed, pull, 10, 11));
    assert_eq!(
        lines(&history),
        [
            "1.78.0 1.79.0 done -",
            "1.78.0 1.79.0 failed update.helper_pull_failed"
        ]
    );
}

#[test]
fn only_versions_and_words_of_this_program_get_in() {
    let mut odd = Run {
        id: "1".repeat(32),
        state: RunState::Failed,
        reason: Some("rm: cannot remove '/secret'"),
        from: "1.78.0".to_owned(),
        target: "1.79.0".to_owned(),
        started: at(1),
        at: at(2),
    };
    let ended = Ended::of_helper(&odd).expect("ended");
    assert_eq!(ended.entry.reason, None);
    assert_eq!(ended.entry.outcome, Outcome::Failed);
    odd.target = String::new();
    assert_eq!(Ended::of_helper(&odd), None);
}

#[test]
fn it_survives_a_restart_and_keeps_the_newest() {
    let directory = tempfile::tempdir().expect("tempdir");
    assert_eq!(History::read(directory.path()), History::default());
    let mut history = History::default();
    for patch in 0..=i64::try_from(KEPT).expect("count") + 3 {
        history.record(&format!("1.0.{patch}"), at(patch), None);
    }
    history.write(directory.path()).expect("write");
    let read = History::read(directory.path());
    assert_eq!(read, history);
    assert_eq!(lines(&read).len(), KEPT);
    assert_eq!(lines(&read)[0], "1.0.22 1.0.23 done -");

    // The helper's last run is older than all of them: it does not push one out.
    let mut later = read.clone();
    later.record("1.0.23", at(30), run(RunState::Done, None, -20, -10));
    assert_eq!(later, read);

    std::fs::write(directory.path().join("update/history.json"), b"{").expect("damage");
    assert_eq!(History::read(directory.path()), History::default());
}
