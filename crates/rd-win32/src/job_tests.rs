//! The job object ends a process's children with it (RD-1560-05). Windows only; these run in
//! GitHub's Windows job.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::KillJob;

/// `cmd` running `ping` for five minutes: the parent, and a child it starts itself.
fn cmd_with_a_child() -> Child {
    Command::new("cmd")
        .args(["/C", "ping -n 300 127.0.0.1 >nul"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start cmd")
}

/// Waits until `job` runs `count` processes, or fails after `limit`.
fn wait_for(job: &KillJob, count: u32, limit: Duration, what: &str) {
    let start = Instant::now();
    loop {
        let active = job.active_processes().expect("count the job's processes");
        if active == count {
            return;
        }
        assert!(start.elapsed() < limit, "{what}: {active} processes");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn terminating_the_job_ends_the_child_the_process_started() {
    let mut parent = cmd_with_a_child();
    let job = KillJob::holding(parent.id()).expect("a job for cmd");
    wait_for(
        &job,
        2,
        Duration::from_secs(10),
        "ping did not start in the job",
    );
    job.terminate().expect("terminate the job");
    let _ = parent.wait();
    wait_for(
        &job,
        0,
        Duration::from_secs(5),
        "a process of the tree outlived the job",
    );
}

#[test]
fn dropping_the_job_ends_its_processes() {
    let mut parent = cmd_with_a_child();
    let job = KillJob::holding(parent.id()).expect("a job for cmd");
    wait_for(
        &job,
        2,
        Duration::from_secs(10),
        "ping did not start in the job",
    );
    drop(job);
    let start = Instant::now();
    while parent.try_wait().expect("poll cmd").is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "cmd outlived its job"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
