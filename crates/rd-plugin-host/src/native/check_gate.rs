//! How much a link check without an account may ask of one hoster (RD-1640-02).
//!
//! The check at the hoster goes out from the person's own address, and a hoster that limits it
//! limits their free downloads as well. So every request the plugin makes for such a check passes
//! this gate: at most [`MAX_REQUESTS`] a run, none after a 429, none after a request the hoster did
//! not answer in time or could not be connected for, and none after [`RUN_DEADLINE`].
//! The plugin gets a coded failure for a request that is refused, which it answers as it does any
//! failed one; the links left over are unknown.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use rd_core::{Failure, FailureKind};

/// The most requests one run makes to one hoster. A hoster asked for every link by itself has
/// that many links checked; one with a batch question gets through a long list with a few.
pub(super) const MAX_REQUESTS: u32 = 50;
/// The most time one run spends at one hoster; a slow one does not hold the LinkGrabber.
pub(super) const RUN_DEADLINE: Duration = Duration::from_secs(120);

tokio::task_local! {
    /// The gate of the running check without an account; unset for every other request.
    static CHECK_GATE: Arc<CheckGate>;
}

/// What one run may still ask of one hoster.
#[derive(Debug)]
pub(super) struct CheckGate {
    left: AtomicU32,
    closed: AtomicBool,
    ends_at: Instant,
}

impl CheckGate {
    pub(super) fn new() -> Arc<Self> {
        Self::with(MAX_REQUESTS, RUN_DEADLINE)
    }

    pub(super) fn with(requests: u32, time: Duration) -> Arc<Self> {
        Arc::new(Self {
            left: AtomicU32::new(requests),
            closed: AtomicBool::new(false),
            ends_at: Instant::now() + time,
        })
    }

    /// Whether another request would be let through.
    pub(super) fn is_open(&self) -> bool {
        !self.closed.load(Ordering::SeqCst)
            && Instant::now() < self.ends_at
            && self.left.load(Ordering::SeqCst) > 0
    }

    /// Ends the run: the hoster said that it is enough, or says nothing at all.
    pub(super) fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    fn take(&self) -> Result<(), Failure> {
        let one_less = |left: u32| left.checked_sub(1);
        if self.is_open()
            && self
                .left
                .try_update(Ordering::SeqCst, Ordering::SeqCst, one_less)
                .is_ok()
        {
            return Ok(());
        }
        Err(Failure::coded(
            FailureKind::Transient {
                retry_after_seconds: None,
            },
            "plugin.check_limit_reached",
            "The link check asked this hoster as often as it may in one run",
        ))
    }
}

/// Runs one plugin call with every request it makes counted against `gate`.
pub(super) async fn within<F: std::future::Future>(gate: Arc<CheckGate>, call: F) -> F::Output {
    CHECK_GATE.scope(gate, call).await
}

/// Lets a plugin request through, or refuses it when the run it belongs to has none left.
/// A request outside a check without an account always passes.
pub(super) fn admit() -> Result<(), Failure> {
    CHECK_GATE.try_with(|gate| gate.take()).unwrap_or(Ok(()))
}

/// Ends the run after an answer that asks for less.
pub(super) fn settle(status: u16) {
    if status == 429 {
        end_run();
    }
}

/// Ends the run after a request that timed out or found nobody to connect to. The next one would
/// wait as long for the same silence, and the other jobs of this hoster wait behind this one.
pub(super) fn unanswered() {
    end_run();
}

fn end_run() {
    let _ = CHECK_GATE.try_with(|gate| gate.close());
}
