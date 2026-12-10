//! The tray build's end when the session ends (RD-1560-41).
//!
//! The tray build has no console, so `rd_files::wait_for_shutdown_signal` never hears a Windows
//! sign-out. tao hears it instead, as `WM_ENDSESSION`: it hands the event loop one last
//! `LoopDestroyed` and calls `std::process::exit(0)` the moment the callback returns. No later
//! event arrives, so "Quit"'s way -- cancel, then wait for `AgentExited` on the loop -- cannot
//! work there: the callback has to cancel the agent and wait for it itself, on the loop's thread.
//!
//! The wait lives here, outside the platform-bound `tray`, so it compiles and is tested on every
//! host; the tray's `LoopDestroyed` arm only calls [`end_run`].

use std::{
    sync::mpsc::{self, RecvTimeoutError},
    time::Duration,
};

use tokio_util::sync::CancellationToken;

/// Held by the agent's run for as long as it runs; dropping it -- the run returned, panicked or
/// was dropped with the runtime -- is what [`RunEnd::wait`] reads as the end.
pub(crate) struct RunAlive {
    /// Never sent on: only its drop counts.
    _sender: mpsc::Sender<()>,
}

/// The other side of [`RunAlive`]: whether the run has ended.
pub(crate) struct RunEnd(mpsc::Receiver<()>);

/// A run's two halves: the one it holds, and the one that waits for it.
pub(crate) fn run_end() -> (RunAlive, RunEnd) {
    let (sender, receiver) = mpsc::channel();
    (RunAlive { _sender: sender }, RunEnd(receiver))
}

impl RunEnd {
    /// Blocks until the run has ended or `grace` has passed; `true` when it ended.
    pub(crate) fn wait(&self, grace: Duration) -> bool {
        !matches!(self.0.recv_timeout(grace), Err(RecvTimeoutError::Timeout))
    }
}

/// Ends the agent the way "Quit" does -- its cancellation token, the one every task of the run
/// watches, game mode's release among them -- and blocks until the run has ended, at most
/// `grace`; `true` when it ended in time.
///
/// Blocking is the point: the caller is tao's last callback, and the process ends when it
/// returns. Windows itself allows a signed-out program only a few seconds.
pub(crate) fn end_run(cancellation: &CancellationToken, run: &RunEnd, grace: Duration) -> bool {
    cancellation.cancel();
    run.wait(grace)
}

#[cfg(test)]
#[path = "session_end_tests.rs"]
mod tests;
