#![cfg(unix)]

use std::time::Duration;

use super::run_to_output_with_input;
use crate::{Stdout, ToolLine, ToolProcess};

/// Only against hanging: what is waited for comes at once or not at all.
const HANGS: Duration = Duration::from_secs(20);

fn shell(script: &str) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("/bin/sh");
    command.args(["-c", script]);
    command
}

/// More than a pipe holds, so it is written while the tool reads.
#[tokio::test]
async fn a_question_reads_its_input_to_the_end() {
    let input = "0123456789abcde\n".repeat(16 * 1024);
    let output = run_to_output_with_input(&mut shell("cat"), input.clone(), HANGS)
        .await
        .expect("inside the limit")
        .expect("sh runs");
    assert_eq!(output.stdout.len(), input.len());
    assert!(output.stdout == input.as_bytes());
}

#[tokio::test]
async fn a_running_tool_reads_its_input_and_then_its_end() {
    let mut process = ToolProcess::spawn_with_input(
        &mut shell("read -r line; echo \"got $line\"; read -r more || echo end"),
        "reader",
        Stdout::Read,
        "https://example.test/a\n".to_owned(),
    )
    .expect("spawn")
    .with_deadline(HANGS);
    for expected in ["got https://example.test/a", "end"] {
        assert_eq!(
            process
                .next_line(std::future::pending())
                .await
                .expect("line"),
            ToolLine::Line(expected.to_owned())
        );
    }
    assert!(process.wait().await.expect("wait").success());
}

#[tokio::test]
async fn a_tool_that_does_not_read_its_input_ends_by_itself() {
    let input = "x".repeat(256 * 1024);
    let output = run_to_output_with_input(&mut shell("echo done; exit 3"), input, HANGS)
        .await
        .expect("inside the limit")
        .expect("sh runs");
    assert_eq!(output.stdout, b"done\n");
    assert_eq!(output.status.code(), Some(3));
}
