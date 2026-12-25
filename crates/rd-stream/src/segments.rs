//! Recording one stream as a sequence of segments (RD-080-09).
//!
//! A long recording is not one process writing one file. It is a series of attempts: the
//! split policy ends a segment deliberately, a dropped connection ends one accidentally, and
//! both continue into the next. The rule that shapes everything here is that **bytes already
//! on disk are never given up** — a disconnect three hours in must cost the three hours it
//! has not recorded yet, and nothing else.
//!
//! The decisions are pure functions over the state so far; only [`record`] touches a process.

use std::{ffi::OsString, path::Path, time::Duration};

use anyhow::Result;
use rd_core::{
    MAX_RECONNECTS, MAX_SEGMENTS, RecordingPolicy, RecordingSegment, RecordingState, SegmentEnd,
    Timestamp, segment_name,
};
use rd_files::NoConsoleWindow as _;
use rd_scheduler::ToolNetwork;
use rd_tools::{ToolProcess, process::Stdout};
use tokio_util::sync::CancellationToken;

use crate::StreamCookies;

/// How often the running segment's size is sampled.
const SIZE_POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Extension streamlink writes; MPEG-TS survives a hard kill, which is why segments are
/// concatenable and why a killed recording is still playable.
pub const SEGMENT_EXTENSION: &str = "ts";

/// What one segment's process did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SegmentOutcome {
    /// The stream ended by itself.
    StreamEnded,
    /// The split policy cut it; the next segment follows immediately.
    Split,
    /// The process died unexpectedly with bytes on disk.
    Dropped,
    /// The user stopped the recording.
    Cancelled,
    /// The process ended without writing anything.
    Empty,
}

/// Whether another segment should be attempted after `outcome`.
///
/// A deliberate split always continues. A drop continues only while there is reconnect budget
/// left, because a stream that is genuinely over looks exactly like one that dropped, and
/// retrying forever would keep a finished recording open indefinitely.
#[must_use]
pub fn should_continue(outcome: SegmentOutcome, reconnects: u32, segments: u32) -> bool {
    if segments >= MAX_SEGMENTS {
        return false;
    }
    match outcome {
        SegmentOutcome::Split => true,
        SegmentOutcome::Dropped => reconnects < MAX_RECONNECTS,
        // Nothing was written, so there is nothing to protect and no reason to think the
        // next attempt would differ.
        SegmentOutcome::StreamEnded | SegmentOutcome::Cancelled | SegmentOutcome::Empty => false,
    }
}

/// How a segment's outcome is recorded on the segment it ended.
#[must_use]
pub const fn end_reason(outcome: SegmentOutcome) -> SegmentEnd {
    match outcome {
        SegmentOutcome::Split => SegmentEnd::Split,
        SegmentOutcome::Dropped => SegmentEnd::Disconnect,
        SegmentOutcome::StreamEnded | SegmentOutcome::Cancelled | SegmentOutcome::Empty => {
            SegmentEnd::Finished
        }
    }
}

/// What to record and with what.
pub struct SegmentTool<'a> {
    pub streamlink: &'a Path,
    pub url: &'a str,
    pub quality: &'a str,
    /// The recording's proxy and the custom CA (RD-1240-08).
    pub network: &'a ToolNetwork,
    /// The recording's cookie profile (RD-1320-03); `None` without one.
    pub cookies: Option<&'a StreamCookies>,
}

/// streamlink's network options (RD-1240-08): the proxy as `--http-proxy` when it carries no
/// credentials. One with credentials reaches streamlink through its environment only, which it
/// reads unless told otherwise, because an argument list is readable by every process on the
/// machine; so does the custom CA (`REQUESTS_CA_BUNDLE`).
pub(crate) fn network_args(network: &ToolNetwork) -> Vec<OsString> {
    network
        .proxy_argument()
        .map(|proxy| vec![OsString::from("--http-proxy"), OsString::from(proxy)])
        .unwrap_or_default()
}

/// A streamlink command with `network`'s environment and options and the cookie file set; the
/// caller adds the rest.
pub(crate) fn streamlink_command(
    streamlink: &Path,
    network: &ToolNetwork,
    cookies: Option<&StreamCookies>,
) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(streamlink);
    command.no_console_window();
    network.apply(&mut command);
    command.args(network_args(network));
    command.args(crate::cookies::cookie_args(cookies));
    command
}

/// The arguments that record one segment into `output`, after the network options.
///
/// Without `--force` (RD-1620-09): `output` is a free name (`crate::resume::free_part`), and
/// should a file have appeared there since, streamlink ends with exit code 1 and leaves it
/// alone. It asks only when both its input and its output are a terminal, and neither is
/// (`ToolProcess::spawn`).
pub(crate) fn segment_args(tool: &SegmentTool<'_>, output: &Path) -> Vec<OsString> {
    vec![
        OsString::from("--output"),
        output_template(output),
        OsString::from("--"),
        OsString::from(tool.url),
        OsString::from(tool.quality),
    ]
}

/// `path` as streamlink's `--output` takes it, a template in which `{title}` is a variable: every
/// brace doubled, which stands for the brace itself (RD-1680-06). The file is `path`, as the
/// resume, the history and the sidecars know it.
fn output_template(path: &Path) -> OsString {
    match path.to_str() {
        Some(text) => text.replace('{', "{{").replace('}', "}}").into(),
        None => path.as_os_str().to_owned(),
    }
}

/// What streamlink said went wrong: its stderr, then the errors from its stdout.
///
/// While it records to a file, streamlink logs to stdout and ends with `error: …` there
/// (RD-1630-07). Only its error lines are taken: the log around them is no reason, and a
/// configuration that sends the stream itself to stdout must not turn footage into a message.
/// They come last, because the last line becomes the file's reason.
fn errors_said(stdout: &str, stderr: &str) -> String {
    let mut said = stderr.to_owned();
    for line in stdout.lines().map(str::trim).filter(|line| is_error(line)) {
        if !said.is_empty() && !said.ends_with('\n') {
            said.push('\n');
        }
        said.push_str(line);
        said.push('\n');
    }
    said
}

/// Whether a line is streamlink's closing error or a log record of that level
/// (`[cli][error] …`, with a time in front when one is configured).
fn is_error(line: &str) -> bool {
    line.starts_with("error:")
        || (line.starts_with('[') && (line.contains("][error] ") || line.contains("][critical] ")))
}

/// Records one segment, returning what ended it, how many bytes it holds and what went wrong.
///
/// `on_progress` is called with the running total across the whole recording, so the queue
/// row shows a number that only ever grows — a segment boundary must not make the progress
/// jump backwards.
pub(crate) async fn record<F>(
    tool: &SegmentTool<'_>,
    output: &Path,
    policy: RecordingPolicy,
    carried_bytes: u64,
    cancellation: &CancellationToken,
    mut on_progress: F,
) -> Result<(SegmentOutcome, u64, String)>
where
    F: FnMut(u64),
{
    let mut command = streamlink_command(tool.streamlink, tool.network, tool.cookies);
    command.args(segment_args(tool, output));
    // Drained, its end kept: streamlink writes the stream to `--output` and its errors to
    // stdout. An unread pipe would stall a recording that can run for hours.
    let mut process = ToolProcess::spawn(&mut command, "streamlink", Stdout::Tail)?;

    let started = std::time::Instant::now();
    let mut ticker = tokio::time::interval(SIZE_POLL_INTERVAL);
    let mut bytes: u64 = 0;
    let mut split = false;

    let status = loop {
        tokio::select! {
            () = cancellation.cancelled() => {
                // MPEG-TS needs no finalisation, so a hard kill leaves a playable file and
                // everything recorded so far is kept.
                process.kill().await;
                break None;
            }
            status = process.wait() => break Some(status?),
            _ = ticker.tick() => {
                if let Ok(meta) = tokio::fs::metadata(output).await {
                    bytes = meta.len();
                    on_progress(carried_bytes + bytes);
                }
                if policy.split.should_split(started.elapsed().as_secs(), bytes) {
                    // Ending the process is what cuts the file. The next segment opens
                    // immediately, so nothing is lost at the boundary.
                    process.kill().await;
                    split = true;
                    break None;
                }
            }
        }
    };

    if let Ok(meta) = tokio::fs::metadata(output).await {
        bytes = meta.len();
    }
    let (stdout, stderr) = process.output_tails().await;
    let errors = errors_said(&stdout, &stderr);

    let outcome = if split {
        SegmentOutcome::Split
    } else if bytes == 0 {
        SegmentOutcome::Empty
    } else {
        match status {
            // Killed by the cancellation branch.
            None => SegmentOutcome::Cancelled,
            Some(status) if status.success() => SegmentOutcome::StreamEnded,
            Some(_) => SegmentOutcome::Dropped,
        }
    };
    Ok((outcome, bytes, errors))
}

/// Appends a finished segment to the recording's history.
pub(crate) fn push_segment(
    state: &mut RecordingState,
    index: u32,
    file_name: String,
    bytes: u64,
    started_at: Timestamp,
    outcome: SegmentOutcome,
) {
    state.segments.push(RecordingSegment {
        index,
        file_name,
        bytes,
        started_at,
        ended_at: Some(Timestamp::now()),
        reason: end_reason(outcome),
    });
    if outcome == SegmentOutcome::Dropped {
        state.reconnects = state.reconnects.saturating_add(1);
    }
}

/// The name of the next segment file.
#[must_use]
pub fn next_name(stem: &str, index: u32) -> String {
    segment_name(stem, index, SEGMENT_EXTENSION)
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsStr, path::Path};

    use super::{
        SegmentOutcome, SegmentTool, end_reason, errors_said, next_name, output_template,
        push_segment, segment_args, should_continue, streamlink_command,
    };
    use rd_core::{MAX_RECONNECTS, MAX_SEGMENTS, ProxyKind, RecordingState, SegmentEnd, Timestamp};
    use rd_scheduler::{ToolNetwork, ToolProxy};
    use secrecy::SecretString;

    #[test]
    fn a_drop_reconnects_while_there_is_budget() {
        assert!(should_continue(SegmentOutcome::Dropped, 0, 1));
        assert!(should_continue(
            SegmentOutcome::Dropped,
            MAX_RECONNECTS - 1,
            1
        ));
        // Bounded: a stream that has genuinely ended looks exactly like one that dropped,
        // and retrying forever would keep a finished recording open.
        assert!(!should_continue(SegmentOutcome::Dropped, MAX_RECONNECTS, 1));
    }

    #[test]
    fn a_split_always_continues_and_an_ending_never_does() {
        assert!(should_continue(SegmentOutcome::Split, 0, 1));
        assert!(!should_continue(SegmentOutcome::StreamEnded, 0, 1));
        assert!(!should_continue(SegmentOutcome::Cancelled, 0, 1));
        // Nothing was written, so there is nothing to protect.
        assert!(!should_continue(SegmentOutcome::Empty, 0, 1));
    }

    #[test]
    fn the_segment_count_is_bounded() {
        assert!(!should_continue(SegmentOutcome::Split, 0, MAX_SEGMENTS));
    }

    #[test]
    fn only_a_disconnect_records_a_gap() {
        assert_eq!(end_reason(SegmentOutcome::Split), SegmentEnd::Split);
        assert_eq!(end_reason(SegmentOutcome::Dropped), SegmentEnd::Disconnect);
        assert_eq!(
            end_reason(SegmentOutcome::StreamEnded),
            SegmentEnd::Finished
        );
        assert!(end_reason(SegmentOutcome::Dropped).leaves_gap());
        assert!(!end_reason(SegmentOutcome::Split).leaves_gap());
    }

    #[test]
    fn a_reconnect_is_counted_and_a_split_is_not() {
        let mut state = RecordingState::default();
        push_segment(
            &mut state,
            1,
            next_name("show", 1),
            100,
            Timestamp::now(),
            SegmentOutcome::Split,
        );
        assert_eq!(state.reconnects, 0);
        push_segment(
            &mut state,
            2,
            next_name("show", 2),
            200,
            Timestamp::now(),
            SegmentOutcome::Dropped,
        );
        assert_eq!(state.reconnects, 1);
        // And what was already recorded is still there — the point of the whole loop.
        assert_eq!(state.total_bytes(), 300);
        assert!(state.segments.iter().any(|s| s.reason.leaves_gap()));
    }

    /// RD-1240-08: the recording's proxy is on streamlink's command line, credentials never.
    #[test]
    fn the_proxy_is_on_the_command_line_and_its_credentials_are_not() {
        let command_line = |network: &ToolNetwork| -> Vec<String> {
            let tool = SegmentTool {
                streamlink: Path::new("streamlink"),
                url: "https://live.example/channel",
                quality: "best",
                network,
                cookies: None,
            };
            let command = streamlink_command(tool.streamlink, network, tool.cookies);
            command
                .as_std()
                .get_args()
                .map(OsStr::to_owned)
                .chain(segment_args(&tool, Path::new("/rec/show.part001.ts")))
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect()
        };
        let proxy = |password: Option<&str>| {
            let password = password.map(|password| SecretString::from(password.to_owned()));
            ToolNetwork::with_proxy(
                ToolProxy::new(
                    ProxyKind::Http,
                    "http://proxy.example:3128".parse().expect("endpoint"),
                    password.as_ref().map(|_| "alice"),
                    password.as_ref(),
                )
                .expect("proxy"),
            )
        };
        let args = command_line(&proxy(None));
        assert_eq!(args[..2], ["--http-proxy", "http://proxy.example:3128/"]);
        assert_eq!(args[2..4], ["--output", "/rec/show.part001.ts"]);

        let args = command_line(&proxy(Some("pr0xy-secret")));
        assert!(!args.iter().any(|arg| arg.contains("pr0xy")), "{args:?}");
        assert!(!args.iter().any(|arg| arg == "--http-proxy"), "{args:?}");

        let args = command_line(&ToolNetwork::direct());
        assert!(!args.iter().any(|arg| arg.contains("proxy")), "{args:?}");
    }

    /// RD-1320-03: a recording carries its cookie file, by path, before its own options.
    #[test]
    fn a_recording_carries_its_cookie_file_by_path() {
        let cookies = crate::StreamCookies::from_rows(vec![rd_core::CookieRow {
            domain: "live.example".to_owned(),
            include_subdomains: true,
            path: "/".to_owned(),
            secure: true,
            expires: 0,
            name: "auth-token".to_owned(),
            value: "recording-secret".to_owned(),
        }])
        .expect("cookies");
        let network = ToolNetwork::direct();
        let tool = SegmentTool {
            streamlink: Path::new("streamlink"),
            url: "https://live.example/channel",
            quality: "best",
            network: &network,
            cookies: Some(&cookies),
        };
        let command = streamlink_command(tool.streamlink, tool.network, tool.cookies);
        let args: Vec<String> = command
            .as_std()
            .get_args()
            .map(OsStr::to_owned)
            .chain(segment_args(&tool, Path::new("/rec/show.part001.ts")))
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args[0], "--http-cookies-file");
        assert!(std::path::Path::new(&args[1]).exists(), "{args:?}");
        assert_eq!(args[2..4], ["--output", "/rec/show.part001.ts"]);
        assert!(
            !args
                .iter()
                .any(|arg| arg.contains("recording-secret") || arg.contains("auth-token")),
            "{args:?}"
        );
    }

    /// RD-1630-07: only the errors of stdout count, after stderr; log lines and footage do not.
    #[test]
    fn only_the_error_lines_of_stdout_are_taken() {
        let stdout = "[cli][info] Opening stream: best (hls)\n\u{0}G@\u{fffd} not an error: x\n\
                      [12:00:01][cli][error] Try 1/1: refused\nerror: Could not open stream\n\
                      [cli][info] Closing currently open stream...\n";
        assert_eq!(
            errors_said(stdout, "a warning"),
            "a warning\n[12:00:01][cli][error] Try 1/1: refused\nerror: Could not open stream\n"
        );
        assert_eq!(errors_said("[cli][info] Stream ended\n", ""), "");
        assert_eq!(errors_said("", "Traceback\n"), "Traceback\n");
    }

    /// RD-1680-06: a brace in the folder or the name is a brace, never a variable.
    #[test]
    fn braces_are_doubled_for_the_output_template() {
        let template = |path: &str| {
            output_template(Path::new(path))
                .to_string_lossy()
                .into_owned()
        };
        assert_eq!(template("/rec/show.ts"), "/rec/show.ts");
        assert_eq!(template("/r {1}/{title}.ts"), "/r {{1}}/{{title}}.ts");
        assert_eq!(template("/rec/open {.ts"), "/rec/open {{.ts");
        assert_eq!(template("/rec/{{x}}.ts"), "/rec/{{{{x}}}}.ts");
    }

    #[test]
    fn segment_names_carry_their_index() {
        assert_eq!(next_name("show", 1), "show.part001.ts");
        assert_eq!(next_name("show", 42), "show.part042.ts");
    }
}
