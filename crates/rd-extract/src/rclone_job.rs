//! rclone upload of a finished package folder to a configured remote
//! (`remote:path/<the package's folder>`), with progress parsed from rclone's JSON log.
//!
//! The upload limit (RD-150-15) reaches rclone as `--bwlimit`, the rate in force when the run
//! starts. A profile switch during a run applies from the next run on: rclone can change its
//! rate live only through its remote-control server — a listening port per upload — and
//! restarting it mid-file throws away the partial file, which costs more than a stale rate.
//!
//! "Move" is two runs (RD-1650-05): `rclone copy` of the folder, and once that is done and no
//! other package may have files there, `rclone move` of the files that were listed before the
//! copy. The second run finds them at the target, compares them and deletes them here. One
//! `rclone move` of the folder deletes from its first file on, where nobody can ask any more
//! whether the folder is still the package's own.

use std::{path::Path, process::Stdio, time::Duration};

use anyhow::{Context, Result};
use rd_core::{PostprocessKind, PostprocessStage, PostprocessState};
use rd_files::NoConsoleWindow as _;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt as _, BufReader};
use tokio_util::sync::CancellationToken;

use crate::{
    Inner,
    rclone_remote::RcloneRemote,
    steps::{Outcome, StepEnd, checkpoint, checkpoint_outcome, codes},
    upload_folder::{self, Reserved},
    upload_shared::{
        files_to_upload, kept_for, other_package, rclone_excludes, remove_empty_folders,
    },
    upload_step::UPLOAD_FAILED,
};

pub(crate) const PROGRESS_INTERVAL: Duration = Duration::from_millis(750);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UploadMode {
    Copy,
    Move,
    /// A copy where "move" is set: the package's local files may be what a second try needs.
    CopyInstead(Unfinished),
}

/// What of a package's post-processing did not succeed (RD-1650-05).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Unfinished {
    Check,
    Unpack,
    PluginStep,
}

impl UploadMode {
    /// The configured mode string; anything unknown falls back to the safe `copy`.
    pub(crate) fn from_setting(value: &str) -> Self {
        if value.eq_ignore_ascii_case("move") {
            Self::Move
        } else {
            Self::Copy
        }
    }

    /// The mode for a package some of whose post-processing did not succeed.
    pub(crate) fn unless(self, unfinished: Option<Unfinished>) -> Self {
        match (self, unfinished) {
            (Self::Move, Some(unfinished)) => Self::CopyInstead(unfinished),
            (mode, _) => mode,
        }
    }

    /// What the step says when this mode is what kept the files here.
    pub(crate) fn kept(self) -> Option<Outcome<'static>> {
        let (code, reason) = match self {
            Self::Copy | Self::Move => return None,
            Self::CopyInstead(Unfinished::Check) => (
                codes::UPLOAD_KEPT_CHECK_FAILED,
                "a check of the package failed",
            ),
            Self::CopyInstead(Unfinished::Unpack) => (
                codes::UPLOAD_KEPT_UNPACK_FAILED,
                "the package could not be unpacked",
            ),
            Self::CopyInstead(Unfinished::PluginStep) => {
                (codes::UPLOAD_KEPT_STEP_FAILED, "a plugin step failed")
            }
        };
        Some(Outcome::new(
            code,
            &[],
            format!("uploaded and kept locally: {reason}"),
        ))
    }

    const fn verb(self) -> &'static str {
        match self {
            Self::Copy | Self::CopyInstead(_) => "copy",
            Self::Move => "move",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct UploadContext<'a> {
    pub remote: &'a str,
    pub mode: UploadMode,
    pub package_name: &'a str,
    pub directory: &'a Path,
    /// The files of `directory` this run is about, by their relative names; `None` is everything
    /// but what an upload leaves alone.
    pub only: Option<&'a [String]>,
    pub executable: Option<&'a str>,
    pub vendor_directory: Option<&'a str>,
    /// The upload limit in bytes per second when the run starts; `None` = unlimited.
    pub bwlimit: Option<u64>,
}

/// `remote:path/<folder>` — the package has a folder of its own remotely
/// ([`crate::upload_folder`]).
pub(crate) fn destination(remote: &str, folder: &str) -> String {
    format!("{}{folder}", around(remote))
}

/// The remote folder the packages' folders are in, with the slash every target has behind it:
/// `nas:` and `nas:/` are two places on some backends, and the one listed is the one written to.
fn around(remote: &str) -> String {
    format!("{}/", remote.trim_end_matches('/'))
}

/// The `--bwlimit` value for a rate in bytes per second; rclone reads a bare number as KiB/s,
/// so the `B` suffix is what keeps the rate exact.
pub(crate) fn bwlimit(bytes_per_second: Option<u64>) -> Option<String> {
    bytes_per_second
        .filter(|rate| *rate > 0)
        .map(|rate| format!("{rate}B"))
}

/// The rclone invocation for one upload.
fn command(tool: &Path, context: &UploadContext<'_>, target: &str) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(tool);
    command.no_console_window();
    // The allowlist plus rclone's own configuration, config password and proxy variables
    // (security review 2026-09-28, finding 7): nothing else of the service's environment.
    rd_postprocess::restrict_environment(&mut command, rd_postprocess::RCLONE_VARIABLES);
    command
        .arg(context.mode.verb())
        .args(["--use-json-log", "--stats", "1s", "-v"]);
    if let Some(rate) = bwlimit(context.bwlimit) {
        command.args(["--bwlimit", &rate]);
    }
    if context.only.is_some() {
        // Read from standard input and word for word. rclone takes no other filter beside it.
        command.args(["--files-from-raw", "-"]);
    } else {
        for pattern in rclone_excludes() {
            command.args(["--exclude", &pattern]);
        }
    }
    command
        // `--` before the positionals, as every other external invocation in the tree does:
        // a configured remote or a package directory beginning with `-` is otherwise read by
        // rclone as a flag rather than as a path. Every flag comes first, since a flag after
        // `--` is read as a third path.
        .arg("--")
        .arg(context.directory)
        .arg(target);
    command
}

/// Transferred/total bytes from one rclone `--use-json-log` stats line.
pub(crate) fn parse_stats_line(line: &str) -> Option<(u64, Option<u64>)> {
    let value: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let stats = value.get("stats")?;
    let bytes = stats.get("bytes")?.as_u64()?;
    let total = stats.get("totalBytes").and_then(|value| value.as_u64());
    Some((bytes, total))
}

pub(crate) fn percent(bytes: u64, total: Option<u64>) -> Option<u8> {
    let total = total.filter(|total| *total > 0)?;
    Some(u8::try_from((bytes.min(total) * 100) / total).unwrap_or(100))
}

/// How long rclone may go without moving a byte before it is taken for hung.
///
/// Not a limit on the whole upload: a large package over a slow line takes hours, and that is
/// not a fault. A run whose byte count has not moved for half an hour is — a dead remote, a
/// credential prompt nobody answers — and before this it kept the post-processing queue for
/// good (audit 1.9.1, INTAKE-05).
pub(crate) const STALL_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// How an rclone run ended.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Ended {
    /// Exit status 0.
    Uploaded,
    /// Any other exit, with the status and the tail of the log.
    Failed(String),
    /// No byte moved for the stall limit; rclone was killed.
    Stalled(Duration),
    /// The service is stopping; rclone was killed and the next start runs the step again.
    Stopped,
    /// The remote did not say which folders it has, so nothing was sent; rclone's words.
    FoldersUnknown(String),
}

/// Runs the upload step: done when rclone exited with status 0, stopped by a shutdown (the
/// step goes back to queued, as an interrupted plugin upload does), failed otherwise.
pub(crate) async fn run(
    inner: &Inner,
    owner: &str,
    context: &UploadContext<'_>,
) -> Result<StepEnd> {
    // What the queue shows and the step keeps: the target without its connection parameters.
    let mut shown = rd_core::redact_remote(context.remote);
    crate::steps::stage(
        inner,
        owner,
        PostprocessStage::Uploading,
        Some(shown.clone()),
    )
    .await?;
    checkpoint(
        inner,
        owner,
        PostprocessKind::Upload,
        context.remote,
        PostprocessState::Running,
        None,
        None,
    )
    .await?;
    let stop = inner.shutdown.child_token();
    let mut other = None;
    let ended = match folder(inner, owner, context).await? {
        Err(ended) => Ok(ended),
        Ok(folder) => {
            let target = destination(context.remote, &folder);
            shown = rd_core::redact_remote(&target);
            crate::steps::stage(
                inner,
                owner,
                PostprocessStage::Uploading,
                Some(shown.clone()),
            )
            .await?;
            if context.mode == UploadMode::Move {
                move_away(inner, owner, context, &target, &stop, &mut other).await
            } else {
                execute(inner, owner, context, &target, &stop, STALL_TIMEOUT).await
            }
        }
    };
    let (state, end, output, outcome) = match ended {
        Ok(Ended::Uploaded) => (
            PostprocessState::Completed,
            StepEnd::Done,
            Some(shown),
            other
                .as_deref()
                .map(kept_for)
                .or_else(|| context.mode.kept()),
        ),
        Ok(Ended::Stopped) => (PostprocessState::Queued, StepEnd::Stopped, None, None),
        Ok(Ended::Failed(tail)) => (
            PostprocessState::Failed,
            StepEnd::Failed,
            None,
            Some(Outcome::detailed(UPLOAD_FAILED, tail)),
        ),
        Ok(Ended::Stalled(limit)) => (
            PostprocessState::Failed,
            StepEnd::Failed,
            None,
            Some(Outcome::new(
                codes::UPLOAD_STALLED,
                &[("minutes", (limit.as_secs() / 60).to_string())],
                format!(
                    "rclone moved no data for {} minutes and was stopped",
                    limit.as_secs() / 60
                ),
            )),
        ),
        Ok(Ended::FoldersUnknown(detail)) => (
            PostprocessState::Failed,
            StepEnd::Failed,
            None,
            Some(upload_folder::unknown(&detail)),
        ),
        Err(error) => (
            PostprocessState::Failed,
            StepEnd::Failed,
            None,
            Some(Outcome::detailed(UPLOAD_FAILED, format!("{error:#}"))),
        ),
    };
    checkpoint_outcome(
        inner,
        owner,
        PostprocessKind::Upload,
        context.remote,
        state,
        output,
        outcome,
    )
    .await?;
    Ok(end)
}

/// The package's folder on the remote, or how the run ends without one.
async fn folder(
    inner: &Inner,
    owner: &str,
    context: &UploadContext<'_>,
) -> Result<std::result::Result<String, Ended>> {
    let remote = match RcloneRemote::locate(
        context.executable,
        context.vendor_directory,
        &around(context.remote),
        None,
    ) {
        Ok(remote) => remote,
        Err(missing) => return Ok(Err(Ended::Failed(missing.to_string()))),
    };
    let place = rd_core::remote_place(context.remote);
    let list = async { remote.folders().await.map_err(|error| error.to_string()) };
    let reserved = upload_folder::reserve(inner, owner, &place, context.package_name, list).await?;
    Ok(match reserved {
        Reserved::Folder(folder) => Ok(folder),
        Reserved::Unknown(detail) => Err(Ended::FoldersUnknown(detail)),
        Reserved::Stopped => Err(Ended::Stopped),
    })
}

/// Copies the package and then has rclone move the files that were there before the copy; `other`
/// is set to the package that keeps it at the copy.
async fn move_away(
    inner: &Inner,
    owner: &str,
    context: &UploadContext<'_>,
    target: &str,
    stop: &CancellationToken,
    other: &mut Option<String>,
) -> Result<Ended> {
    *other = other_package(inner, owner, context.directory).await?;
    let mut files = files_to_upload(context.directory).await;
    // The list has one name per line; a name with a line break in it is copied and stays.
    files.retain(|file| !file.contains(['\n', '\r']));
    let copy = UploadContext {
        mode: UploadMode::Copy,
        ..*context
    };
    let ended = execute(inner, owner, &copy, target, stop, STALL_TIMEOUT).await?;
    if ended != Ended::Uploaded || other.is_some() {
        return Ok(ended);
    }
    *other = other_package(inner, owner, context.directory).await?;
    if other.is_some() {
        return Ok(ended);
    }
    if !files.is_empty() {
        let listed = UploadContext {
            only: Some(&files),
            ..*context
        };
        let ended = execute(inner, owner, &listed, target, stop, STALL_TIMEOUT).await?;
        if ended != Ended::Uploaded {
            return Ok(ended);
        }
    }
    remove_empty_folders(context.directory).await;
    Ok(Ended::Uploaded)
}

pub(crate) async fn execute(
    inner: &Inner,
    owner: &str,
    context: &UploadContext<'_>,
    target: &str,
    stop: &CancellationToken,
    stall: Duration,
) -> Result<Ended> {
    let Some(tool) = rd_core::locate_tool(context.executable, context.vendor_directory, "rclone")
    else {
        anyhow::bail!("rclone not found (settings, vendor folder or PATH)");
    };
    let mut command = command(&tool.path, context, target);
    command
        .stdin(if context.only.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    // A stop or a stall ends rclone and whatever it started (RD-1560-05).
    let mut child = rd_tools::ProcessTree::spawn(&mut command).context("spawn rclone")?;
    let stderr = child.take_stderr().context("rclone stderr")?;
    if let Some(files) = context.only {
        let mut stdin = child.take_stdin().context("rclone stdin")?;
        let list: String = files
            .iter()
            .flat_map(|file| [file.as_str(), "\n"])
            .collect();
        // Beside the reading below, so a long list and a full log do not wait for each other. An
        // rclone that ends before it has read everything says why itself.
        tokio::spawn(async move {
            let _ = stdin.write_all(list.as_bytes()).await;
        });
    }
    // Split on bytes and read each line lossily: `lines()` ends at the first line that is not
    // UTF-8 (a file name in a legacy encoding), and a pipe nobody drains any more is one rclone
    // blocks on once it is full (audit 1.9.1, INTAKE-05).
    let mut segments = BufReader::new(stderr).split(b'\n');
    let mut tail: Vec<String> = Vec::new();
    let mut last_progress = std::time::Instant::now() - PROGRESS_INTERVAL;
    let mut moved: Option<u64> = None;
    let mut deadline = tokio::time::Instant::now() + stall;
    loop {
        let segment = tokio::select! {
            () = stop.cancelled() => {
                let _ = child.kill().await;
                return Ok(Ended::Stopped);
            }
            () = tokio::time::sleep_until(deadline) => {
                let _ = child.kill().await;
                return Ok(Ended::Stalled(stall));
            }
            segment = segments.next_segment() => segment,
        };
        let Ok(Some(segment)) = segment else {
            break;
        };
        let line = String::from_utf8_lossy(&segment);
        let line = line.trim_end_matches('\r');
        if let Some((bytes, total)) = parse_stats_line(line) {
            // Only bytes that moved count as life; rclone prints its stats every second
            // whether anything moves or not.
            if moved.is_none_or(|before| bytes > before) {
                moved = Some(bytes);
                deadline = tokio::time::Instant::now() + stall;
            }
            if last_progress.elapsed() >= PROGRESS_INTERVAL {
                last_progress = std::time::Instant::now();
                let _ = inner
                    .database
                    .postprocess_progress(
                        owner.to_owned(),
                        PostprocessKind::Upload,
                        context.remote.to_owned(),
                        PostprocessStage::Uploading,
                        percent(bytes, total),
                        Some(rd_core::redact_remote(target)),
                    )
                    .await;
            }
            continue;
        }
        // Non-stats log lines: keep a short tail as the failure message.
        if tail.len() >= 20 {
            tail.remove(0);
        }
        tail.push(line.to_owned());
    }
    let status = child.wait().await.context("wait for rclone")?;
    let tail = rd_core::redact_remote_in(&tail.join("\n"), context.remote);
    Ok(if status.success() {
        Ended::Uploaded
    } else {
        Ended::Failed(format!(
            "rclone exit status {}\n{tail}",
            status.code().unwrap_or(-1)
        ))
    })
}

#[cfg(test)]
#[path = "rclone_job_tests.rs"]
mod tests;
