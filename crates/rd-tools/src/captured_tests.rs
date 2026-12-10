#![cfg(unix)]

use std::time::{Duration, Instant};

use super::{Keep, run_captured};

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
/// program that prints without end.
#[tokio::test]
async fn data_past_its_limit_kills_the_program() {
    let started = Instant::now();
    let mut command = shell("while :; do echo line; done");
    let error = run_captured(
        &mut command,
        Keep::Whole(1024),
        Some(Duration::from_secs(30)),
    )
    .await
    .expect("ended long before the limit")
    .expect_err("more than the limit");
    assert_eq!(error.kind(), std::io::ErrorKind::FileTooLarge);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

/// A process the program left behind that still holds its output does not hold the caller:
/// the pipe is read for [`super::PIPE_GRACE`] after the program has ended, not to its end.
#[tokio::test]
async fn a_process_left_behind_does_not_hold_the_output() {
    let started = Instant::now();
    let mut command = shell("sleep 5 & echo done");
    let output = run_captured(&mut command, Keep::Whole(1024), None)
        .await
        .expect("no limit")
        .expect("sh runs");
    assert_eq!(output.stdout, b"done\n");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
}

/// RD-1560-05: the time limit ends the program's children, not the program alone.
#[tokio::test]
async fn the_time_limit_ends_the_child_the_program_started() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let pid_file = directory.path().join("sleep.pid");
    let mut command = shell(&format!(
        "sleep 300 & echo $! > '{}'; wait",
        pid_file.display()
    ));
    let started = Instant::now();
    let result = run_captured(
        &mut command,
        Keep::Nothing,
        Some(Duration::from_millis(500)),
    )
    .await;
    assert!(result.is_err(), "the limit passed");
    let sleep: u32 = std::fs::read_to_string(&pid_file)
        .expect("sh wrote the id of sleep")
        .trim()
        .parse()
        .expect("a process id");
    while running(sleep) == Some(true) {
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "sleep {sleep} outlived the time limit"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
