//! How the tray build ends: "Quit" from the menu or a shortcut, the agent's run ending on its
//! own, and the session ending under it -- a Windows sign-out, or macOS terminating the app
//! (RD-1560-41). Split from `tray.rs`, which keeps the event loop.

use std::time::{Duration, Instant};

use tao::event_loop::ControlFlow;

use super::Agent;
use crate::session_end;

/// How long "Quit" and the session's end wait for the agent to wind down before exiting anyway.
const QUIT_GRACE: Duration = Duration::from_secs(3);

impl Agent {
    /// "Quit": the agent is cancelled, and the loop waits for its `AgentExited`, at most
    /// [`QUIT_GRACE`].
    pub(super) fn quit(&mut self) {
        tracing::info!("shutting down on tray request");
        self.cancellation.cancel();
        self.quit_deadline = Some(Instant::now() + QUIT_GRACE);
    }

    /// tao's last event: the session ends (`WM_ENDSESSION` on Windows, where the console events
    /// of `rd_files::wait_for_shutdown_signal` never reach a program without a console), and tao
    /// ends the process as soon as this returns. No `AgentExited` arrives after it, so the agent
    /// is cancelled as on "Quit" and waited for here, at most [`QUIT_GRACE`] -- long enough for
    /// game mode to lift its hold instead of leaving the queue paused at the service.
    pub(super) fn on_session_end(&mut self) {
        tracing::info!("shutting down: the session ends");
        if !session_end::end_run(&self.cancellation, &self.run_end, QUIT_GRACE) {
            tracing::warn!("agent did not stop within the shutdown grace period");
        }
        // The icon lingers in the notification area unless it is dropped before the process goes.
        self.tray = None;
    }

    pub(super) fn check_quit_deadline(&mut self) {
        if self.quit_deadline.is_some_and(|at| Instant::now() >= at) {
            tracing::warn!("agent did not stop within the shutdown grace period");
            self.finish(None);
        }
    }

    /// Sleeps until the shutdown grace period runs out, or indefinitely while nothing is
    /// waiting on a clock.
    pub(super) fn control_flow(&self) -> ControlFlow {
        match self.quit_deadline {
            Some(at) => ControlFlow::WaitUntil(at),
            None => ControlFlow::Wait,
        }
    }

    /// Ends the process the way `main` does: the agent's account of the error, if any, on
    /// stderr, and the exit code that goes with it.
    ///
    /// Goes through `crate::conclude` rather than ending on 1, so that "another Click'n'Load
    /// listener has the port" reaches a launcher from the tray path too, and
    /// an agent whose program was replaced continues as the new one (RD-190-07).
    pub(super) fn finish(&mut self, error: Option<anyhow::Error>) -> ! {
        // The icon lingers in the notification area unless it is dropped before
        // the process goes away.
        self.tray = None;
        let Some(error) = error else {
            std::process::exit(0);
        };
        std::process::exit(i32::from(crate::conclude(&error)));
    }
}
