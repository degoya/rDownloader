//! A started program and every program it starts in turn, stopped together (RD-1560-05).
//!
//! Killing a child ends that one process. yt-dlp and streamlink start ffmpeg, a user's script
//! starts whatever it likes, and all of those kept running after a stop or a time limit: writing
//! into the download folder, and holding the output pipe open, so a reader waiting for its end
//! waited for good. So a program the service starts and follows is the root of a tree of its
//! own: on Unix the leader of a new process group, on Windows the first process in a job object
//! (`rd_win32::KillJob`). [`ProcessTree::kill`] - and dropping the tree - ends the whole group or
//! job, then the program itself.
//!
//! What it does not reach: on Unix a process that leaves the group itself (`setsid`, a daemon),
//! and the processes a program left behind when it ended by itself. Once the program has been
//! waited for, its id is free again, and a signal to a group of that id could reach a group the
//! id has since been given to; so a stop, a time limit and a drop all signal while the program
//! still holds its id. On Windows the job ends with its last handle, so what is still in it when
//! the tree is dropped ends then too, and leaving it needs the job's permission, which this job
//! does not give.

use std::{io, process::ExitStatus};

use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};

use crate::NoConsoleWindow as _;

/// A started program whose children end with it; see the module documentation.
///
/// The spawn wiring every caller shares is applied here: `kill_on_drop`, no console window
/// ([`crate::NoConsoleWindow`]) and the group or job. The standard handles and the environment
/// are the caller's, because they differ between an archive tool, a script and a downloader.
#[derive(Debug)]
pub struct ProcessTree {
    child: Child,
    #[cfg(windows)]
    job: Option<rd_win32::KillJob>,
}

impl ProcessTree {
    /// Starts `command` as the root of a tree of its own.
    ///
    /// On Windows the program is placed in its job right after the start; a job Windows refuses
    /// is logged and the program runs without one, ended alone as before: a missing job must
    /// not keep a program from running.
    ///
    /// # Errors
    ///
    /// When the program cannot be started.
    pub fn spawn(command: &mut Command) -> io::Result<Self> {
        command.kill_on_drop(true).no_console_window();
        #[cfg(unix)]
        command.process_group(0);
        let child = command.spawn()?;
        #[cfg(windows)]
        let job = child
            .id()
            .and_then(|pid| match rd_win32::KillJob::holding(pid) {
                Ok(job) => Some(job),
                Err(error) => {
                    tracing::warn!(%error, "program started without a job; a stop ends it alone");
                    None
                }
            });
        Ok(Self {
            child,
            #[cfg(windows)]
            job,
        })
    }

    /// The program's process id while it has not been waited for.
    #[must_use]
    pub fn id(&self) -> Option<u32> {
        self.child.id()
    }

    /// The program's standard input, when the caller asked for a pipe; once.
    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.child.stdin.take()
    }

    /// The program's standard output, when the caller asked for a pipe; once.
    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.child.stdout.take()
    }

    /// The program's standard error, when the caller asked for a pipe; once.
    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.child.stderr.take()
    }

    /// Waits for the program itself to end.
    ///
    /// # Errors
    ///
    /// When waiting fails.
    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        self.child.wait().await
    }

    /// How the program itself ended, or `None` while it runs; does not wait.
    ///
    /// # Errors
    ///
    /// When asking the system fails.
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    /// Ends the whole tree, then the program, and waits for the program.
    ///
    /// # Errors
    ///
    /// When the program had already been waited for, or the kill fails; callers that stop a run
    /// have decided its outcome already and drop this.
    pub async fn kill(&mut self) -> io::Result<()> {
        self.end_tree();
        self.child.kill().await
    }

    /// Signals every process of the tree, without waiting; a no-op once the program has been
    /// waited for on Unix (see the module documentation).
    fn end_tree(&mut self) {
        #[cfg(unix)]
        if let Some(group) = self
            .child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(rustix::process::Pid::from_raw)
        {
            // The program has not been waited for, so its id - the group's - is still its own.
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
        #[cfg(windows)]
        if let Some(job) = &self.job {
            let _ = job.terminate();
        }
    }
}

impl Drop for ProcessTree {
    /// An aborted task takes the tree with it: the group or job is signalled here, the program
    /// itself by `kill_on_drop`.
    fn drop(&mut self) {
        self.end_tree();
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use std::{process::Stdio, time::Duration};

    use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

    use super::ProcessTree;

    /// `sh` that starts a `sleep` in the background, prints its id and waits for it, with the
    /// stderr pipe both of them hold; the `sleep` is the child a stop used to leave behind.
    async fn shell_with_a_child() -> (ProcessTree, tokio::process::ChildStderr, u32) {
        let mut command = tokio::process::Command::new("/bin/sh");
        command
            .args(["-c", "sleep 300 & echo $!; wait"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut tree = ProcessTree::spawn(&mut command).expect("spawn sh");
        let stderr = tree.take_stderr().expect("stderr");
        let mut line = String::new();
        BufReader::new(tree.take_stdout().expect("stdout"))
            .read_line(&mut line)
            .await
            .expect("read the child's id");
        let sleep = line.trim().parse().expect("a process id");
        assert_ne!(running(sleep), Some(false), "sleep {sleep} started");
        (tree, stderr, sleep)
    }

    /// Whether the process `pid` still runs, where `/proc` says it (Linux); a zombie waiting
    /// for its new parent has ended. Elsewhere the closed pipe is the evidence.
    fn running(pid: u32) -> Option<bool> {
        cfg!(target_os = "linux").then(|| {
            std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
                stat.rsplit_once(')')
                    .is_some_and(|(_, rest)| !rest.trim_start().starts_with('Z'))
            })
        })
    }

    /// Whether `pid` ends within a second. The closed pipe is not the end yet: a killed process
    /// closes its files first and becomes a zombie a moment later, and `/proc` shows it running
    /// in between (RD-1580-06).
    async fn ends(pid: u32) -> bool {
        for _ in 0..1000 {
            if running(pid) != Some(true) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        false
    }

    /// The pipe ends within a second: every process that held it has ended.
    async fn closes(mut stderr: tokio::process::ChildStderr) {
        let mut rest = Vec::new();
        tokio::time::timeout(Duration::from_secs(1), stderr.read_to_end(&mut rest))
            .await
            .expect("every holder of stderr ended within a second")
            .expect("read stderr");
    }

    #[tokio::test]
    async fn a_kill_ends_the_child_the_program_started() {
        let (mut tree, stderr, sleep) = shell_with_a_child().await;
        let _ = tree.kill().await;
        closes(stderr).await;
        assert!(ends(sleep).await, "sleep {sleep} outlived the stop");
    }

    #[tokio::test]
    async fn dropping_the_tree_ends_the_child_the_program_started() {
        let (tree, stderr, sleep) = shell_with_a_child().await;
        drop(tree);
        closes(stderr).await;
        assert!(ends(sleep).await, "sleep {sleep} outlived the drop");
    }
}
