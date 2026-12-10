//! The requests that end one of our long-running processes in order (RD-1560-32): the service
//! (`rdownloader serve`) and the capture agent each had a copy of this wait, and the agent's knew
//! no Windows event but Ctrl-C. It sits beside the other process helpers of this crate
//! (`ProcessTree`, `child_process`) because both binaries depend on it already.

/// Waits until the process is asked to end: Ctrl-C everywhere, `SIGTERM` on Unix, and on Windows
/// also the console window closing and the system shutting down (RD-180-02).
///
/// Windows ends the process a few seconds after a close or shutdown event whatever it does, so
/// that one is best effort; `rdownloader stop` is the stop that waits for the queue. A process
/// without a console -- the agent's tray build -- receives neither console event: it ends through
/// its event loop instead, whose last event on a sign-out or shutdown (`WM_ENDSESSION`) cancels
/// the agent and waits for it (`rd-capture`'s `session_end`, RD-1560-41).
pub async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};

        let Ok(mut terminate) = signal(SignalKind::terminate()) else {
            let _ = tokio::signal::ctrl_c().await;
            return;
        };
        tokio::select! {
            result = tokio::signal::ctrl_c() => { let _ = result; }
            _ = terminate.recv() => {}
        }
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows::{ctrl_close, ctrl_shutdown};

        let (Ok(mut close), Ok(mut system)) = (ctrl_close(), ctrl_shutdown()) else {
            let _ = tokio::signal::ctrl_c().await;
            return;
        };
        tokio::select! {
            result = tokio::signal::ctrl_c() => { let _ = result; }
            _ = close.recv() => {}
            _ = system.recv() => {}
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::time::Duration;

    use super::wait_for_shutdown_signal;

    /// `SIGTERM` -- what `systemd` and `docker stop` send -- ends the wait, and only once the
    /// wait has its handler: the first poll installs it before the signal is raised.
    #[tokio::test]
    async fn a_terminate_signal_ends_the_wait() {
        let mut waiting = Box::pin(wait_for_shutdown_signal());
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut waiting)
                .await
                .is_err(),
            "nothing asked the process to end yet"
        );
        rustix::process::kill_process(rustix::process::getpid(), rustix::process::Signal::TERM)
            .expect("raise SIGTERM");
        tokio::time::timeout(Duration::from_secs(10), waiting)
            .await
            .expect("SIGTERM ends the wait");
    }
}
