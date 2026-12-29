//! How much a link check without an account may ask of one hoster (RD-1640-02).
//!
//! The check at the hoster goes out from the person's own address, and a hoster that limits it
//! limits their free downloads as well. So every request the plugin makes for such a check passes
//! this gate: at most [`MAX_REQUESTS`] a run, none after a 429, none after a request the hoster did
//! not answer in time or could not be connected for, and none after [`RUN_DEADLINE`].
//! The plugin gets a coded failure for a request that is refused, which it answers as it does any
//! failed one; the links left over are unknown.
//!
//! A run that got no answer may go on after a pause with what is left of it
//! ([`CheckGate::reopen`], RD-1740-07). An account's check has a gate too, which only notes that a
//! request got no answer; its further tries end at the first silence like a run without an account.
//!
//! A countdown and a captcha are refused with the same failure (RD-1650-12): a check nobody is
//! waiting for neither holds the run nor asks a person or a paid service, and a call that needed
//! one of them has not seen the file's page, so it says no link is gone.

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
    /// The gate of the running link check; unset for every other request.
    static CHECK_GATE: Arc<CheckGate>;
}

/// What one run may still ask of one hoster.
#[derive(Debug)]
pub(super) struct CheckGate {
    left: AtomicU32,
    closed: AtomicBool,
    /// Whether the running call was refused a countdown or a captcha.
    paused: AtomicBool,
    /// Whether a request got no answer since the gate was last opened.
    unanswered: AtomicBool,
    /// Whether the hoster asked for less; nothing opens the gate again.
    refused: AtomicBool,
    ends_at: Instant,
    kind: Kind,
}

/// What a gate holds back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    /// A run without an account: its number, its time, pauses, and everything after a silence.
    WithoutAccount,
    /// The first try of an account's check: nothing, it takes note.
    Account,
    /// A further try of an account's check: its time and everything after a silence.
    AccountAgain,
}

impl CheckGate {
    pub(super) fn new() -> Arc<Self> {
        Self::with(MAX_REQUESTS, RUN_DEADLINE)
    }

    /// The gate of an account's check, for its first try or a further one.
    pub(super) fn of_account(again: bool) -> Arc<Self> {
        let kind = if again {
            Kind::AccountAgain
        } else {
            Kind::Account
        };
        Self::of(kind, u32::MAX, RUN_DEADLINE)
    }

    pub(super) fn with(requests: u32, time: Duration) -> Arc<Self> {
        Self::of(Kind::WithoutAccount, requests, time)
    }

    fn of(kind: Kind, requests: u32, time: Duration) -> Arc<Self> {
        Arc::new(Self {
            left: AtomicU32::new(requests),
            closed: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            unanswered: AtomicBool::new(false),
            refused: AtomicBool::new(false),
            ends_at: Instant::now() + time,
            kind,
        })
    }

    /// Whether another request would be let through.
    pub(super) fn is_open(&self) -> bool {
        !self.closed.load(Ordering::SeqCst)
            && Instant::now() < self.ends_at
            && self.left.load(Ordering::SeqCst) > 0
    }

    /// Ends the run for good: the hoster said that it is enough.
    pub(super) fn refuse(&self) {
        self.refused.store(true, Ordering::SeqCst);
        self.close();
    }

    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    /// Whether a request got no answer and the hoster did not ask for less.
    pub(super) fn is_unanswered(&self) -> bool {
        self.unanswered.load(Ordering::SeqCst) && !self.refused.load(Ordering::SeqCst)
    }

    /// Lets a run that got no answer go on after `pause`, with the requests and the time it has
    /// left. `false` when it had its answers, or when nothing is left of it.
    pub(super) fn reopen(&self, pause: Duration) -> bool {
        if !self.is_unanswered()
            || self.left.load(Ordering::SeqCst) == 0
            || Instant::now() + pause >= self.ends_at
        {
            return false;
        }
        self.unanswered.store(false, Ordering::SeqCst);
        self.closed.store(false, Ordering::SeqCst);
        true
    }

    /// Whether the call that just ended was refused a countdown or a captcha; the next one starts
    /// anew.
    pub(super) fn take_paused(&self) -> bool {
        self.paused.swap(false, Ordering::SeqCst)
    }

    fn take(&self) -> Result<(), Failure> {
        if self.kind == Kind::Account {
            return Ok(());
        }
        let one_less = |left: u32| left.checked_sub(1);
        if self.is_open()
            && self
                .left
                .try_update(Ordering::SeqCst, Ordering::SeqCst, one_less)
                .is_ok()
        {
            return Ok(());
        }
        Err(refused(
            "The link check asked this hoster as often as it may in one run",
        ))
    }
}

fn refused(message: &str) -> Failure {
    Failure::coded(
        FailureKind::Transient {
            retry_after_seconds: None,
        },
        "plugin.check_limit_reached",
        message,
    )
}

/// Runs one plugin call with every request it makes counted against `gate`.
pub(super) async fn within<F: std::future::Future>(gate: Arc<CheckGate>, call: F) -> F::Output {
    CHECK_GATE.scope(gate, call).await
}

/// Lets a plugin request through, or refuses it when the run it belongs to has none left.
/// A request outside a link check always passes.
pub(super) fn admit() -> Result<(), Failure> {
    CHECK_GATE.try_with(|gate| gate.take()).unwrap_or(Ok(()))
}

/// Refuses a countdown or a captcha of a check without an account. Every other one passes.
pub(super) fn admit_pause() -> Result<(), Failure> {
    CHECK_GATE
        .try_with(|gate| {
            if gate.kind != Kind::WithoutAccount {
                return Ok(());
            }
            gate.paused.store(true, Ordering::SeqCst);
            Err(refused(
                "A link check without an account neither waits nor solves a captcha",
            ))
        })
        .unwrap_or(Ok(()))
}

/// Ends the run after an answer that asks for less.
pub(super) fn settle(status: u16) {
    if status == 429 {
        let _ = CHECK_GATE.try_with(|gate| gate.refuse());
    }
}

/// Ends the run after a request that timed out or found nobody to connect to. The next one would
/// wait as long for the same silence, and the other jobs of this hoster wait behind this one.
pub(super) fn unanswered() {
    note_unanswered();
    let _ = CHECK_GATE.try_with(|gate| gate.close());
}

/// Takes note of a request that got no answer, also of one whose connection broke, after which
/// the run goes on.
pub(super) fn note_unanswered() {
    let _ = CHECK_GATE.try_with(|gate| gate.unanswered.store(true, Ordering::SeqCst));
}
