//! The service's background tasks, watched (RD-1560-08): [`supervised`] puts the end and the
//! panic of a task into the log under its name, and [`periodic`], [`Ticks`] and [`pause`] are
//! the one way a loop here waits for its next round -- always beside a shutdown token, so no
//! loop starts another round once the stop began.
//!
//! The service's loops used to be `tokio::spawn` with the handle thrown away: a panic ended the
//! backup schedule or the notification delivery until the next restart, said only on standard
//! error, which a Windows service started without a console does not have. Nine of them had no
//! shutdown token and kept going through the stop. A task that ended is not started again: that
//! is decided once the log shows it happens. A repository lint
//! (`crates/rdownloader/tests/repo_lints/background_loops.rs`) keeps `tokio::time::interval` and
//! sleeping loops of the HTTP crates in this module.

use std::{any::Any, future::Future, time::Duration};

use tokio::{task::JoinHandle, time::MissedTickBehavior};
use tokio_util::sync::CancellationToken;

/// The code of the line a background task's panic leaves in the log.
pub const TASK_PANICKED: &str = "background_task.panicked";
/// The code of the line a background task's end leaves in the log.
pub const TASK_ENDED: &str = "background_task.ended";
/// The code of the line every panic of the process leaves in the log.
pub const PANICKED: &str = "process.panicked";

/// Puts every panic of the process into the log (RD-1560-08), and with it into the log store:
/// standard error, where the default hook writes, is nowhere for a Windows service started
/// without a console. Replaces the default hook; the log's console layer still writes the line
/// to standard error. The backtrace is there when `RUST_BACKTRACE` asks for one.
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let location = info
            .location()
            .map_or_else(String::new, |at| format!("{}:{}", at.file(), at.line()));
        let thread = std::thread::current();
        let backtrace = std::backtrace::Backtrace::capture();
        let backtrace = match backtrace.status() {
            std::backtrace::BacktraceStatus::Captured => backtrace.to_string(),
            _ => String::new(),
        };
        tracing::error!(
            code = PANICKED,
            thread = thread.name().unwrap_or("unnamed"),
            %location,
            panic = %panic_text(info.payload()),
            %backtrace,
            "a panic"
        );
    }));
}

/// Runs `future` as a task of its own and logs how it ended, under `name`: a panic as an error
/// with [`TASK_PANICKED`], a return at debug level with [`TASK_ENDED`].
///
/// The handle is the watcher's: it finishes once the line is written. Aborting it leaves the
/// task running.
pub fn supervised<F>(name: &'static str, future: F) -> JoinHandle<()>
where
    F: Future<Output = ()> + Send + 'static,
{
    let task = tokio::spawn(future);
    tokio::spawn(async move {
        match task.await {
            Ok(()) => tracing::debug!(task = name, code = TASK_ENDED, "a background task ended"),
            Err(error) if error.is_panic() => {
                let panic = panic_text(error.into_panic().as_ref());
                tracing::error!(
                    task = name,
                    code = TASK_PANICKED,
                    %panic,
                    "a background task panicked; it does not run again until the service restarts"
                );
            }
            Err(_) => {
                tracing::debug!(
                    task = name,
                    code = TASK_ENDED,
                    "a background task was cancelled"
                );
            }
        }
    })
}

/// What a panic said, for the log.
#[must_use]
pub fn panic_text(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic without a message".to_owned())
}

/// Runs `tick` `start_delay` from now and every `every` after that, until `shutdown` is
/// cancelled, as a [`supervised`] task named `name`.
///
/// A tick that is running when the stop begins finishes; no tick starts after it. The period
/// is measured from the start of one tick to the start of the next, and a tick that takes
/// longer than `every` delays the next one instead of bursting ([`MissedTickBehavior::Delay`]).
/// A loop that keeps something between its ticks, or does something first, runs [`Ticks`]
/// inside its own [`supervised`] task instead.
pub fn periodic<Tick, Fut>(
    name: &'static str,
    start_delay: Duration,
    every: Duration,
    shutdown: CancellationToken,
    mut tick: Tick,
) -> JoinHandle<()>
where
    Tick: FnMut() -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    supervised(name, async move {
        let mut ticks = Ticks::new(start_delay, every, shutdown);
        while ticks.next().await {
            tick().await;
        }
    })
}

/// The rounds of a loop: the first `start_delay` after it was made, then one every `every`,
/// none once `shutdown` is cancelled.
///
/// Made inside the task that waits on it: it needs the runtime's timer.
pub struct Ticks {
    interval: tokio::time::Interval,
    shutdown: CancellationToken,
}

impl Ticks {
    /// Rounds on [`MissedTickBehavior::Delay`]; `every` is at least a millisecond.
    #[must_use]
    pub fn new(start_delay: Duration, every: Duration, shutdown: CancellationToken) -> Self {
        let every = every.max(Duration::from_millis(1));
        let mut interval =
            tokio::time::interval_at(tokio::time::Instant::now() + start_delay, every);
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        Self { interval, shutdown }
    }

    /// The same rounds with another answer to a round that was missed, for a loop whose
    /// rhythm matters (the backup schedule keeps to its half minutes).
    #[must_use]
    pub fn missed(mut self, behavior: MissedTickBehavior) -> Self {
        self.interval.set_missed_tick_behavior(behavior);
        self
    }

    /// Waits for the next round; `false` once the stop began, then and every time after.
    pub async fn next(&mut self) -> bool {
        if self.shutdown.is_cancelled() {
            return false;
        }
        tokio::select! {
            biased;
            () = self.shutdown.cancelled() => false,
            _ = self.interval.tick() => !self.shutdown.is_cancelled(),
        }
    }
}

/// Waits `delay` unless the stop begins first; answers whether the loop goes on. For a loop
/// whose pause is read anew each round, from the settings.
pub async fn pause(shutdown: &CancellationToken, delay: Duration) -> bool {
    if shutdown.is_cancelled() {
        return false;
    }
    tokio::select! {
        biased;
        () = shutdown.cancelled() => false,
        () = tokio::time::sleep(delay) => !shutdown.is_cancelled(),
    }
}

#[cfg(test)]
#[path = "background_tests.rs"]
mod tests;
