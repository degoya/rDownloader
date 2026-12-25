//! A tool that reads something on its standard input (RD-1680-06): the address yt-dlp
//! (`--batch-file -`) and gallery-dl (`--input-file -`) work on.
//!
//! The text and then the end of the input is all the tool finds there, so one that decides to
//! prompt still fails as it does with the null device.

use std::{
    process::{Output, Stdio},
    time::Duration,
};

use anyhow::Result;
use rd_files::ProcessTree;
use tokio::{io::AsyncWriteExt as _, process::Command, time::error::Elapsed};

use crate::process::{ANSWER_LIMIT, Keep, Stdout, ToolProcess};

/// The stdin of a program that is given `input`.
pub(crate) fn stdio(input: Option<&str>) -> Stdio {
    if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    }
}

/// Writes `input` to the started program and closes its stdin.
///
/// On a task of its own, because a pipe takes only so much at once. A program that ended or
/// closed its stdin without reading it all is no error here: how it ended says what happened.
pub(crate) fn feed(tree: &mut ProcessTree, input: Option<String>) {
    if let Some(input) = input
        && let Some(mut stdin) = tree.take_stdin()
    {
        tokio::spawn(async move {
            if stdin.write_all(input.as_bytes()).await.is_ok() {
                let _ = stdin.flush().await;
            }
        });
    }
}

impl ToolProcess {
    /// [`Self::spawn`] for a tool that reads `input` on its stdin.
    pub fn spawn_with_input(
        command: &mut Command,
        name: &str,
        stdout: Stdout,
        input: String,
    ) -> Result<Self> {
        Self::start(command, name, stdout, Some(input))
    }
}

/// [`crate::run_to_output`] for a tool that reads `input` on its stdin.
pub async fn run_to_output_with_input(
    command: &mut Command,
    input: String,
    timeout: Duration,
) -> Result<std::io::Result<Output>, Elapsed> {
    ask(command, timeout, Some(input)).await
}

/// [`crate::run_to_output`], with `input` as the tool's stdin when there is one.
pub(crate) async fn ask(
    command: &mut Command,
    timeout: Duration,
    input: Option<String>,
) -> Result<std::io::Result<Output>, Elapsed> {
    rd_files::restrict_environment(command, rd_files::TOOL_VARIABLES);
    crate::process::speak_utf8(command);
    crate::workdir::isolate(command);
    let keep = Keep::Whole(ANSWER_LIMIT);
    crate::captured::run_fed(command, keep, Some(timeout), input).await
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
