//! Where a `jk` script is evaluated: in a process of its own, which ends at the script's
//! deadline whatever the script is doing (RD-1620-14).
//!
//! **Why a process.** QuickJS ends a script only where it asks its interrupt handler, and not
//! every built-in function does that on its way. A thread cannot be ended from outside; a process
//! can, so one limit covers whatever a script is doing, without a list to keep up.
//!
//! **Which program.** This one: the service and the capture agent call [`enter`] first thing in
//! `main`. Started with [`ARGUMENT`], the program evaluates one script and ends there; started in
//! any other way, it remembers its own path and starts it when a script is to be evaluated. So
//! nothing is packaged beside it, on any platform.
//!
//! **The conversation.** The script goes to the child's standard input, the key comes back on
//! its standard output with exit code 0; any other code is a refusal, its reason on standard
//! error. The child ends itself at the deadline, even when nobody waits for it any more; the
//! parent ends a child that does not answer [`STARTUP`] later.

use std::{
    ffi::OsString,
    io::{Read as _, Write as _},
    path::PathBuf,
    process::Stdio,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail};
use rd_files::NoConsoleWindow as _;
use tokio::{
    io::AsyncWriteExt as _,
    process::{Child, Command},
    sync::Semaphore,
};

use crate::{
    Refusal, RefusalKind,
    jk::{self, Budget, MAX_JK_BYTES, MAX_JS_TICKS},
    pace::{self, Pace},
};

/// The first argument of a process that evaluates one script; the second is its time in
/// milliseconds. Not a command a person uses, so no help text names it.
pub const ARGUMENT: &str = "evaluate-click-and-load-key";

/// How long a script may run.
const JK_BUDGET: Duration = Duration::from_millis(250);

/// How long the process may take beside the script's own time: to come up, on a machine under
/// load or with a scanner reading the program first, and to hand its answer over.
const STARTUP: Duration = Duration::from_secs(10);

/// How many scripts are evaluated at the same time. A person answering a Click'n'Load button
/// does it once; a caller that finds no free place is refused at once instead of queuing.
pub(crate) const MAX_CONCURRENT: usize = 2;

/// The most the parent keeps of either output: a key is 32 characters, a reason one line.
const MAX_OUTPUT_BYTES: usize = 4 * 1024;

/// The child's exit codes beside 0.
const EXIT_REFUSED: i32 = 1;
const EXIT_TIMED_OUT: i32 = 3;

static INSTALLED: OnceLock<Evaluator> = OnceLock::new();

/// Call first in `main`. In a process started with [`ARGUMENT`] this evaluates the script and
/// ends the process; in any other it makes this program the one that evaluates scripts.
pub fn enter() {
    let mut arguments = std::env::args_os().skip(1);
    if arguments.next().is_some_and(|first| first == ARGUMENT) {
        let time = arguments
            .next()
            .and_then(|value| value.to_str()?.parse().ok())
            .map_or(JK_BUDGET, Duration::from_millis);
        std::process::exit(answer(time));
    }
    // Read now: after an update the path may lead to the next version, which takes the same
    // argument, while the system's own link to a replaced program leads nowhere.
    // Without a path scripts are refused; a plain key still works.
    if let Ok(program) = std::env::current_exe() {
        let _ = INSTALLED.set(Evaluator::new(program, vec![ARGUMENT.into()]));
    }
}

/// The evaluator [`enter`] installed; none in a program that never called it.
pub(crate) fn installed() -> Option<&'static Evaluator> {
    INSTALLED.get()
}

/// The key `source` holds: read straight out of it, or evaluated by `evaluator`.
pub(crate) async fn resolve_key(
    source: &str,
    evaluator: Option<&Evaluator>,
) -> Result<[u8; 16], Refusal> {
    let invalid = |error: anyhow::Error| Refusal::new(RefusalKind::InvalidKey, error);
    if let Some(key) = jk::extract_static_key(source).map_err(invalid)? {
        return Ok(key);
    }
    if source.len() > MAX_JK_BYTES {
        return Err(invalid(anyhow::anyhow!(
            "CNL jk script exceeds its size limit"
        )));
    }
    jk::callable(source).map_err(invalid)?;
    let evaluator = evaluator
        .context("this program evaluates no CNL jk script")
        .map_err(invalid)?;
    let result = evaluator.evaluate(source).await?;
    jk::decode_key(&result).map_err(invalid)
}

/// Starts the processes that evaluate scripts, and counts them.
pub(crate) struct Evaluator {
    program: PathBuf,
    /// The arguments before the script's time.
    arguments: Vec<OsString>,
    pub(crate) time: Duration,
    pub(crate) startup: Duration,
    /// A place is held until the process has ended, not until its caller stops waiting.
    pub(crate) places: Arc<Semaphore>,
    /// Beside the places: how many scripts are evaluated within a minute.
    pub(crate) pace: Pace,
}

impl Evaluator {
    pub(crate) fn new(program: PathBuf, arguments: Vec<OsString>) -> Self {
        Self {
            program,
            arguments,
            time: JK_BUDGET,
            startup: STARTUP,
            places: Arc::new(Semaphore::new(MAX_CONCURRENT)),
            pace: Pace::new(pace::MAX_HAND_OVERS, pace::WINDOW),
        }
    }

    /// What the function in `source` returned, as a string.
    async fn evaluate(&self, source: &str) -> Result<String, Refusal> {
        let busy =
            |reason: &'static str| Refusal::new(RefusalKind::RateLimited, anyhow::anyhow!(reason));
        let place = Arc::clone(&self.places)
            .try_acquire_owned()
            .map_err(|_| busy("CNL jk evaluation places are all taken"))?;
        if !self.pace.admit(Instant::now()) {
            return Err(busy("more CNL jk scripts than are evaluated per minute"));
        }
        let invalid = |error: anyhow::Error| Refusal::new(RefusalKind::InvalidKey, error);
        let mut child = self
            .command()
            .spawn()
            .context("start the CNL jk evaluation")
            .map_err(invalid)?;
        let source = source.to_owned();
        let within = self.time + self.startup;
        // A task of its own, so a caller that goes away leaves neither the process nor its
        // place behind.
        let told = tokio::spawn(async move {
            let told = tokio::time::timeout(within, converse(&mut child, &source)).await;
            if !matches!(told, Ok(Ok(_))) {
                // Ends the process and waits until it is gone.
                let _ = child.kill().await;
            }
            drop(place);
            told.context("CNL jk evaluation did not answer in time")?
        });
        let result = told
            .await
            .context("CNL jk evaluation ended without a result")
            .map_err(invalid)?;
        result.map_err(invalid)
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command
            .args(&self.arguments)
            .arg(self.time.as_millis().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .no_console_window();
        // The program is this one, so it finds its libraries the way this one did.
        rd_files::restrict_environment(&mut command, &["LD_LIBRARY_PATH"]);
        command
    }
}

/// Hands `source` to `child` and waits for its answer and its end.
async fn converse(child: &mut Child, source: &str) -> Result<String> {
    let (Some(mut input), Some(output), Some(errors)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        bail!("CNL jk evaluation has no pipes");
    };
    let hand_over = async move {
        // A child that ended early reads nothing more; its exit code says why.
        let _ = input.write_all(source.as_bytes()).await;
        let _ = input.flush().await;
        // The end of the script, for the child that reads to it.
        drop(input);
    };
    let ((), output, errors, status) = tokio::join!(
        hand_over,
        rd_files::read_tail(output, MAX_OUTPUT_BYTES),
        rd_files::read_tail(errors, MAX_OUTPUT_BYTES),
        child.wait(),
    );
    let status = status.context("wait for the CNL jk evaluation")?;
    if status.code() == Some(EXIT_TIMED_OUT) {
        bail!("CNL jk execution timed out");
    }
    if !status.success() {
        bail!(
            "CNL jk evaluation refused ({status}): {}",
            String::from_utf8_lossy(&errors).trim()
        );
    }
    // The last word: the answer is the last thing the child writes.
    Ok(String::from_utf8_lossy(&output)
        .split_whitespace()
        .last()
        .unwrap_or_default()
        .to_owned())
}

/// The child's side: reads the script from standard input, evaluates it for at most `time` and
/// writes what it returned. Answers the code the process is to end with.
pub(crate) fn answer(time: Duration) -> i32 {
    match evaluated(time) {
        Ok(result) => {
            let mut output = std::io::stdout();
            match writeln!(output, "{result}").and_then(|()| output.flush()) {
                Ok(()) => 0,
                Err(_) => EXIT_REFUSED,
            }
        }
        Err(error) => {
            // For the parent's log; with nobody reading it, the code alone has to do.
            let _ = writeln!(std::io::stderr(), "{error:#}");
            EXIT_REFUSED
        }
    }
}

fn evaluated(time: Duration) -> Result<String> {
    let mut source = String::new();
    let limit = u64::try_from(MAX_JK_BYTES).unwrap_or(u64::MAX);
    std::io::stdin()
        .take(limit.saturating_add(1))
        .read_to_string(&mut source)
        .context("read the CNL jk script")?;
    if source.len() > MAX_JK_BYTES {
        bail!("CNL jk script exceeds its size limit");
    }
    let deadline = Instant::now() + time;
    // Ends the process at the deadline whatever the engine is doing then: this is the limit, the
    // engine's own interrupt handler only its polite form. Without it nothing is evaluated.
    std::thread::Builder::new()
        .name("cnl-jk-deadline".to_owned())
        .spawn(move || {
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
            std::process::exit(EXIT_TIMED_OUT);
        })
        .context("start the CNL jk deadline")?;
    let budget = Budget {
        ticks: MAX_JS_TICKS,
        deadline,
    };
    // One word on one line, so nothing a script returns is taken for something else.
    let result = jk::evaluate_jk(&source, budget)?;
    jk::decode_key(&result)?;
    Ok(result.trim().to_owned())
}
