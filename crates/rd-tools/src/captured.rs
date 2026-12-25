//! A program run to its end with its output collected, bounded (RD-1560-05).
//!
//! The post-processing steps ran ffmpeg, rclone and the user's scripts with `Command::output`,
//! which keeps everything a program prints, and each wired stdin, `kill_on_drop`, the console
//! flag and the time limit itself. [`run_captured`] is that run once: the tree of
//! [`rd_files::ProcessTree`], stdin the null device, standard output kept as the caller says
//! ([`Keep`]), the last 64 KiB of standard error, an optional time limit. The environment stays
//! the caller's - ffmpeg, rclone and a script each get their own.
//!
//! The pipes are read on tasks of their own ([`Drain`]) and waited for only [`PIPE_GRACE`] once
//! the program has ended: a process the program left behind that still holds a pipe would
//! otherwise hold the caller until its time limit, or for good where there is none.

use std::{
    collections::VecDeque,
    io,
    process::{Output, Stdio},
    sync::Arc,
    time::Duration,
};

use rd_files::ProcessTree;
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    sync::{Notify, oneshot},
    task::JoinHandle,
    time::error::Elapsed,
};

/// How long a pipe is still read once its program has ended, or a stop has killed it: the rest
/// of what was written arrives at once, so what takes longer is a process left behind.
pub const PIPE_GRACE: Duration = Duration::from_millis(500);

/// What a run keeps of a pipe.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Keep {
    /// Nothing: the pipe is the null device.
    Nothing,
    /// The last this many bytes; the rest is read and dropped. A log, where the end explains.
    Tail(usize),
    /// All of it up to this many bytes; one byte more ends the run with `FileTooLarge`. Data,
    /// where a cut answer would read as a whole one.
    Whole(usize),
}

/// Runs `command` to its end and collects its output; see the module documentation.
///
/// The nested result is [`crate::process::run_to_output`]'s: `Err` is the time limit, which
/// ended the whole tree; the inner `Err` a program that did not start, failed to be waited
/// for, or printed more than [`Keep::Whole`] allows - that one is killed at once.
pub async fn run_captured(
    command: &mut Command,
    stdout: Keep,
    limit: Option<Duration>,
) -> Result<io::Result<Output>, Elapsed> {
    run_fed(command, stdout, limit, None).await
}

/// [`run_captured`], with `input` as the program's stdin when there is one.
pub(crate) async fn run_fed(
    command: &mut Command,
    stdout: Keep,
    limit: Option<Duration>,
    input: Option<String>,
) -> Result<io::Result<Output>, Elapsed> {
    command
        .stdin(crate::input::stdio(input.as_deref()))
        .stdout(if stdout == Keep::Nothing {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .stderr(Stdio::piped());
    let mut tree = match ProcessTree::spawn(command) {
        Ok(tree) => tree,
        Err(error) => return Ok(Err(error)),
    };
    crate::input::feed(&mut tree, input);
    let run = collect(&mut tree, stdout);
    // At the limit the future is dropped, and with it the tree: its drop ends every process.
    match limit {
        Some(limit) => tokio::time::timeout(limit, run).await,
        None => Ok(run.await),
    }
}

async fn collect(tree: &mut ProcessTree, keep: Keep) -> io::Result<Output> {
    let stdout = Drain::start(tree.take_stdout(), keep);
    let stderr = Drain::start(tree.take_stderr(), Keep::Tail(crate::process::STDERR_TAIL));
    let status = tokio::select! {
        status = tree.wait() => status?,
        () = stdout.overflowed() => {
            let _ = tree.kill().await;
            return Err(too_large(keep));
        }
    };
    let stdout = stdout.finish(PIPE_GRACE).await;
    if stdout.overflow {
        return Err(too_large(keep));
    }
    let stderr = stderr.finish(PIPE_GRACE).await;
    Ok(Output {
        status,
        stdout: stdout.bytes,
        stderr: stderr.bytes,
    })
}

fn too_large(keep: Keep) -> io::Error {
    let limit = match keep {
        Keep::Whole(limit) | Keep::Tail(limit) => limit,
        Keep::Nothing => 0,
    };
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        format!("the program printed more than {limit} bytes"),
    )
}

/// What a [`Drain`] read.
#[derive(Debug, Default)]
pub(crate) struct Drained {
    pub(crate) bytes: Vec<u8>,
    /// [`Keep::Whole`] was passed; `bytes` is then empty.
    pub(crate) overflow: bool,
}

/// A pipe read on a task of its own from the moment the program exists, so the program never
/// blocks on a full one, that can be told to stop.
pub(crate) struct Drain {
    task: JoinHandle<Drained>,
    /// Dropped or sent: the task stops reading and hands back what it kept.
    stop: Option<oneshot::Sender<()>>,
    /// Notified once [`Keep::Whole`] is passed.
    overflow: Arc<Notify>,
}

impl Drain {
    /// Starts reading `pipe`, keeping what `keep` says. No pipe reads as empty.
    pub(crate) fn start<R>(pipe: Option<R>, keep: Keep) -> Self
    where
        R: AsyncRead + Unpin + Send + 'static,
    {
        let (stop, stopped) = oneshot::channel();
        let overflow = Arc::new(Notify::new());
        let notify = Arc::clone(&overflow);
        let task = tokio::spawn(async move {
            match pipe {
                Some(pipe) => drain(pipe, keep, stopped, &notify).await,
                None => Drained::default(),
            }
        });
        Self {
            task,
            stop: Some(stop),
            overflow,
        }
    }

    /// Resolves once the pipe has passed [`Keep::Whole`]; never for any other drain.
    pub(crate) async fn overflowed(&self) {
        self.overflow.notified().await;
    }

    /// What was read, once the pipe has ended - or after `grace`, when a process left behind
    /// still holds it: reading then stops and what was kept is handed back.
    ///
    /// A drain task that panicked or was cancelled reads as empty: a lost diagnostic must not
    /// change how a run is reported.
    pub(crate) async fn finish(mut self, grace: Duration) -> Drained {
        if let Ok(done) = tokio::time::timeout(grace, &mut self.task).await {
            return done.unwrap_or_default();
        }
        drop(self.stop.take());
        self.task.await.unwrap_or_default()
    }
}

/// Reads `pipe` to its end, or until `stopped` fires, keeping what `keep` says.
async fn drain<R: AsyncRead + Unpin>(
    mut pipe: R,
    keep: Keep,
    mut stopped: oneshot::Receiver<()>,
    overflow: &Notify,
) -> Drained {
    let (limit, whole) = match keep {
        Keep::Nothing => return Drained::default(),
        Keep::Tail(limit) => (limit, false),
        Keep::Whole(limit) => (limit, true),
    };
    let mut kept = VecDeque::with_capacity(limit.min(READ_CHUNK));
    let mut chunk = vec![0_u8; READ_CHUNK];
    loop {
        let read = tokio::select! {
            _ = &mut stopped => break,
            read = pipe.read(&mut chunk) => read,
        };
        // A read error ends the stream: the pipe is gone, and what was kept is the best account.
        let read = match read {
            Ok(0) | Err(_) => break,
            Ok(read) => read,
        };
        kept.extend(&chunk[..read]);
        if kept.len() > limit {
            if whole {
                overflow.notify_one();
                return Drained {
                    bytes: Vec::new(),
                    overflow: true,
                };
            }
            let excess = kept.len() - limit;
            kept.drain(..excess);
        }
    }
    Drained {
        bytes: kept.into(),
        overflow: false,
    }
}

const READ_CHUNK: usize = 8 * 1024;

#[cfg(test)]
#[path = "captured_tests.rs"]
mod tests;
