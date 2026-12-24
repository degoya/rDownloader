#![cfg(unix)]

use std::time::Duration;

use super::{Keep, run_captured};

/// Only against hanging: what is waited for comes at once or not at all.
const HANGS: Duration = Duration::from_secs(20);

fn shell(script: &str) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("/bin/sh");
    command.args(["-c", script]);
    command
}

/// Whether `pid` still runs, where `/proc` says it (Linux); a zombie has ended.
fn running(pid: u32) -> Option<bool> {
    cfg!(target_os = "linux").then(|| {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            stat.rsplit_once(')')
                .is_some_and(|(_, rest)| !rest.trim_start().starts_with('Z'))
        })
    })
}

#[tokio::test]
async fn a_log_keeps_its_end_and_data_is_kept_whole() {
    let mut command = shell("printf 'abcdefghij'; printf 'warning' >&2");
    let output = run_captured(&mut command, Keep::Tail(4), Some(Duration::from_secs(30)))
        .await
        .expect("inside the limit")
        .expect("sh runs");
    assert_eq!(output.stdout, b"ghij");
    assert_eq!(output.stderr, b"warning");
    let mut command = shell("printf 'abcdefghij'");
    let output = run_captured(&mut command, Keep::Whole(10), None)
        .await
        .expect("no limit")
        .expect("sh runs");
    assert_eq!(output.stdout, b"abcdefghij");
}

/// Data past its limit ends the run at once instead of filling the memory or waiting for a
/// program that prints without end. The closed pipe does not end this one, it ignores that
/// signal: only the kill does, or the time limit, which is an error of its own.
#[tokio::test]
async fn data_past_its_limit_kills_the_program() {
    let mut command = shell("trap '' PIPE; while :; do echo line; done");
    let error = run_captured(&mut command, Keep::Whole(1024), Some(HANGS))
        .await
        .expect("killed for its output, not at the time limit")
        .expect_err("more than the limit");
    assert_eq!(error.kind(), std::io::ErrorKind::FileTooLarge);
}

/// A process the program left behind that still holds its output does not hold the caller:
/// the pipe is read for [`super::PIPE_GRACE`] after the program has ended, not to its end.
#[tokio::test]
async fn a_process_left_behind_does_not_hold_the_output() {
    // The one left behind outlives the wait for it three times over.
    let mut command = shell("sleep 60 & echo done");
    let output = tokio::time::timeout(HANGS, run_captured(&mut command, Keep::Whole(1024), None))
        .await
        .expect("the output was not read to the end of the process left behind")
        .expect("no limit")
        .expect("sh runs");
    assert_eq!(output.stdout, b"done\n");
}

/// RD-1560-05: the time limit ends the program's children, not the program alone.
#[tokio::test]
async fn the_time_limit_ends_the_child_the_program_started() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let pid_file = directory.path().join("sleep.pid");
    let script = format!("sleep 300 & echo $! > '{}'; wait", pid_file.display());
    let mut started = None;
    // The case is about a program that had started its child by the time limit. A machine too
    // busy to get that far within the first limit gets a longer one.
    for limit in [500, 5_000, 20_000].map(Duration::from_millis) {
        let result = run_captured(&mut shell(&script), Keep::Nothing, Some(limit)).await;
        assert!(result.is_err(), "the limit passed");
        started = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|pid| pid.trim().parse::<u32>().ok());
        if started.is_some() {
            break;
        }
    }
    let sleep = started.expect("sh wrote the id of sleep");
    // The signal is sent, the end comes a moment later.
    tokio::time::timeout(HANGS, async {
        while running(sleep) == Some(true) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("sleep {sleep} outlived the time limit"));
}
