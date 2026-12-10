//! An invocation's two clocks: the execution deadline a computing guest runs against, and the
//! wait budget a hoster countdown or a captcha takes its time from.
//!
//! The epoch callback is here too, because it is where the two meet: it ends a guest whose
//! deadline has passed, and otherwise hands the worker back to the executor before the guest
//! goes on (RD-1560-11).

use std::time::{Duration, Instant};

use wasmtime::UpdateDeadline;

use super::PluginStoreState;

/// Ticks between two looks at the deadline, each one a yield to the executor.
///
/// One tick, [`super::EPOCH_TICK`]: a guest that computes for a second hands its worker back a
/// hundred times. `Continue` instead kept the worker until the deadline or the fuel ran out --
/// on a `current_thread` runtime, every other task on it, timers included, stood still for
/// that long. Yielding is only allowed because every guest call is an `*_async` one; a
/// synchronous entry point would trap on it, which is why none exists.
pub(crate) const YIELD_TICKS: u64 = 1;

/// What the store does when the epoch reaches its deadline: interrupt the guest once the
/// wall-clock deadline has passed, otherwise yield and look again one tick later.
///
/// The deadline is wall-clock rather than counted in ticks because waits push it forward: the
/// epoch keeps ticking while the guest is parked in a host call, and a hoster countdown must
/// not trip the timeout meant for computing.
pub(crate) fn on_epoch(state: &PluginStoreState) -> UpdateDeadline {
    if Instant::now() >= state.execution_deadline {
        UpdateDeadline::Interrupt
    } else {
        UpdateDeadline::Yield(YIELD_TICKS)
    }
}

impl PluginStoreState {
    /// Grants the plugin a hoster countdown: the waited time is taken off the wait budget
    /// and added to the execution deadline. `None` means the budget is exhausted.
    pub(crate) fn claim_wait(&mut self, requested: Duration) -> Option<Duration> {
        if requested > self.wait_budget {
            return None;
        }
        self.wait_budget -= requested;
        self.execution_deadline += requested;
        Some(requested)
    }

    /// Gives back what a reservation made with [`Self::claim_wait`] did not use.
    ///
    /// A captcha reserves what answering *may* take -- a manual timeout of minutes -- and is
    /// often answered in seconds. Without the return the rest was gone from the wait budget,
    /// and the execution deadline stood minutes ahead, so the compute timeout no longer held
    /// for whatever the plugin did after the answer (RD-1560-11).
    pub(crate) fn return_unused_wait(&mut self, reserved: Duration, used: Duration) {
        let unused = reserved.saturating_sub(used);
        self.wait_budget += unused;
        self.execution_deadline = self
            .execution_deadline
            .checked_sub(unused)
            .unwrap_or(self.execution_deadline);
    }

    /// Remaining waiting time, for diagnostics and tests.
    #[must_use]
    pub(crate) fn wait_budget(&self) -> Duration {
        self.wait_budget
    }

    /// Credits time spent inside a host call back to the execution deadline.
    ///
    /// The epoch counter runs while the guest is parked in a socket read, so without this a
    /// slow server would trip the *compute* timeout. The guest's own instruction budget is
    /// untouched -- fuel still runs out on a spinning plugin -- but waiting on the network no
    /// longer counts as thinking.
    pub(crate) fn credit_host_time(&mut self, elapsed: Duration) {
        self.execution_deadline += elapsed;
    }
}
