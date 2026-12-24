//! The completion state machine: it decides when the queue has finished a cycle of work,
//! runs the configured action exactly once for it, and lets a person cancel a power action
//! while the countdown runs.

use jiff::tz::TimeZone;
use rd_core::{SignedDuration, Timestamp};
use std::{sync::Arc, time::Duration, time::Instant};

use serde::Serialize;
use tokio::sync::RwLock;
use utoipa::ToSchema;

use crate::{
    adapter::{PowerAdapter, PowerCapabilities, PowerState},
    settings::{CompletionAction, PowerSettings},
};

/// A power action waiting out its countdown.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct PendingAction {
    pub action: CompletionAction,
    pub runs_at: Timestamp,
    /// The work cycle this action belongs to; a restart mid-countdown resumes the same one.
    pub cycle: u64,
}

/// How long a reading of the battery and the metered flag stays good (RD-1560-23). Asking means
/// starting `nmcli` or `pmset`, and a pause on battery that starts half a minute late costs
/// nothing a person notices.
pub const STATE_REFRESH: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct PowerStatus {
    pub capabilities: PowerCapabilities,
    /// The battery and metered context as last read, at most [`STATE_REFRESH`] old; both
    /// `null` while neither pause setting is on, because nothing reads it then.
    pub state: PowerState,
    pub action: CompletionAction,
    /// Set while a power action is configured but has no local approval, so the UI can say
    /// why nothing will happen.
    pub approval_missing: bool,
    pub pending: Option<PendingAction>,
    pub quiet: bool,
    pub quiet_until: Option<Timestamp>,
    /// Set while quiet hours hold notifications back: when they go out, as one summary
    /// (RD-1260-04). The web interface holds its own desktop notifications until then too.
    pub notifications_quiet_until: Option<Timestamp>,
    /// Why the queue is paused by the network context, if it is.
    pub paused_reason: Option<&'static str>,
    /// Whether the machine is currently being kept awake.
    pub inhibiting: bool,
    /// Whether the machine should be kept awake now and is not: the platform refused, or the
    /// helper that held it ended (RD-1650-21). Asked again once the queue has been idle.
    pub inhibit_failed: bool,
}

#[derive(Debug)]
struct ServiceState {
    settings: PowerSettings,
    timezone: TimeZone,
    state: PowerState,
    /// When `state` was last asked of the platform; `None` while no setting needs it.
    probed_at: Option<Instant>,
    /// Increments whenever the queue goes from idle to busy; the action fires once per
    /// cycle, which is what makes it exactly-once across restarts and queue flicker.
    cycle: u64,
    /// The last cycle whose completion action already fired.
    completed_cycle: u64,
    busy: bool,
    pending: Option<PendingAction>,
    /// Held while the machine is being kept awake; dropping it releases the inhibition.
    inhibition: Option<crate::adapter::Inhibition>,
    /// Whether the held inhibition covers the display, so a changed setting re-acquires.
    inhibits_display: bool,
    /// Set after a failed attempt, so a platform that cannot do this is not asked again every
    /// tick. Cleared when the queue goes idle, which is the next honest moment to retry.
    inhibit_failed: bool,
    /// Bumped every time the inhibition wish changes. Taking an inhibition means spawning a
    /// platform helper, which happens with the lock released; this is what tells the caller
    /// coming back whether the wish it acted on is still the current one, or whether the
    /// queue went idle — or the display setting moved — while the helper was starting.
    inhibit_generation: u64,
}

impl Default for ServiceState {
    fn default() -> Self {
        Self {
            settings: PowerSettings::default(),
            timezone: TimeZone::UTC,
            state: PowerState::default(),
            probed_at: None,
            cycle: 0,
            completed_cycle: 0,
            busy: false,
            pending: None,
            inhibition: None,
            inhibits_display: false,
            inhibit_failed: false,
            inhibit_generation: 0,
        }
    }
}

/// Cloneable handle shared by the scheduler loop and the REST layer.
#[derive(Clone)]
pub struct PowerService {
    adapter: Arc<dyn PowerAdapter>,
    state: Arc<RwLock<ServiceState>>,
    /// The quiet-hours settings once more, readable without awaiting the lock (RD-1260-04):
    /// the capture stream decides frame by frame, synchronously, whether a toast waits.
    quiet: Arc<std::sync::Mutex<QuietSnapshot>>,
}

/// What [`PowerService::notifications_quiet_until`] needs of the settings.
#[derive(Debug)]
struct QuietSnapshot {
    hours: rd_limits::QuietHours,
    timezone: TimeZone,
    defers_notifications: bool,
}

impl Default for QuietSnapshot {
    fn default() -> Self {
        Self {
            hours: rd_limits::QuietHours::default(),
            timezone: TimeZone::UTC,
            defers_notifications: false,
        }
    }
}

impl std::fmt::Debug for PowerService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PowerService")
            .finish_non_exhaustive()
    }
}

impl Default for PowerService {
    fn default() -> Self {
        Self::new(crate::adapter::platform_adapter())
    }
}

impl PowerService {
    #[must_use]
    pub fn new(adapter: Arc<dyn PowerAdapter>) -> Self {
        Self {
            adapter,
            state: Arc::new(RwLock::new(ServiceState::default())),
            quiet: Arc::default(),
        }
    }

    /// Applies the settings and the schedule timezone; called on start and on every save.
    /// The zone goes in as the stored [`rd_core::IanaZone`] or as a jiff zone.
    pub async fn apply(&self, settings: PowerSettings, timezone: impl Into<TimeZone>) {
        let timezone = timezone.into();
        let mut state = self.state.write().await;
        // Turning the action off or withdrawing the approval cancels a running countdown:
        // the user just said they do not want it.
        let keeps_pending = settings.completion_action != CompletionAction::None
            && (!settings.completion_action.is_destructive() || settings.power_actions_allowed);
        if !keeps_pending {
            state.pending = None;
        }
        *self
            .quiet
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = QuietSnapshot {
            hours: settings.quiet_hours.clone(),
            timezone: timezone.clone(),
            defers_notifications: settings.quiet_hours_defer_notifications,
        };
        state.settings = settings;
        state.timezone = timezone;
    }

    /// When the notifications quiet hours hold back go out, or `None` while none are held
    /// (RD-1260-04). Synchronous, for the capture stream's frame filter.
    #[must_use]
    pub fn notifications_quiet_until(&self, now: Timestamp) -> Option<Timestamp> {
        let quiet = self
            .quiet
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !quiet.defers_notifications {
            return None;
        }
        quiet.hours.ends_after(&quiet.timezone, now)
    }

    /// Restores the cycle counters after a restart, so a completed cycle stays completed.
    pub async fn restore(&self, cycle: u64, completed_cycle: u64) {
        let mut state = self.state.write().await;
        state.cycle = cycle;
        state.completed_cycle = completed_cycle;
    }

    /// The cycle counters, for persisting them.
    pub async fn cycles(&self) -> (u64, u64) {
        let state = self.state.read().await;
        (state.cycle, state.completed_cycle)
    }

    /// Re-reads the platform context when a setting needs it and the last reading is older than
    /// [`STATE_REFRESH`]; called on every supervision tick.
    ///
    /// The only readers are `pause_on_battery` and `pause_on_metered`, both off by default, and
    /// asking starts `nmcli` or `pmset`: probed every five seconds regardless, that was some
    /// 17 000 processes a day nothing depended on (RD-1560-23). The web interface shows only the
    /// pause reason those two settings produce, not the context itself.
    pub async fn refresh_state(&self) {
        self.refresh_state_at(Instant::now()).await;
    }

    /// [`PowerService::refresh_state`] at `now`, for a test that moves the clock by hand.
    pub async fn refresh_state_at(&self, now: Instant) {
        {
            let mut state = self.state.write().await;
            if !state.settings.pause_on_battery && !state.settings.pause_on_metered {
                // Not kept: a reading from when a setting was on would be stale by the time
                // one is switched on again.
                state.state = PowerState::default();
                state.probed_at = None;
                return;
            }
            let fresh = state
                .probed_at
                .is_some_and(|at| now.saturating_duration_since(at) < STATE_REFRESH);
            if fresh {
                return;
            }
        }
        // Probed with the lock released, as `set_inhibited` takes an inhibition: a helper that
        // is slow to answer must not park `status` and `hold_reason` behind it.
        let probed = self.adapter.state().await;
        let mut state = self.state.write().await;
        state.state = probed;
        state.probed_at = Some(now);
    }

    /// Whether the network context asks for the queue to hold, and why.
    pub async fn hold_reason(&self) -> Option<&'static str> {
        let state = self.state.read().await;
        if state.settings.pause_on_battery && state.state.on_battery == Some(true) {
            return Some("battery");
        }
        if state.settings.pause_on_metered && state.state.metered == Some(true) {
            return Some("metered");
        }
        None
    }

    /// Whether resource-intensive work should wait right now.
    pub async fn is_quiet(&self, now: Timestamp) -> bool {
        let state = self.state.read().await;
        state.settings.quiet_hours.is_quiet(&state.timezone, now)
    }

    /// Whether post-processing should be deferred right now.
    pub async fn defers_postprocess(&self, now: Timestamp) -> bool {
        let state = self.state.read().await;
        state.settings.quiet_hours_defer_postprocess
            && state.settings.quiet_hours.is_quiet(&state.timezone, now)
    }

    /// Whether notification delivery should be grouped until the quiet period ends.
    pub async fn defers_notifications(&self, now: Timestamp) -> bool {
        let state = self.state.read().await;
        state.settings.quiet_hours_defer_notifications
            && state.settings.quiet_hours.is_quiet(&state.timezone, now)
    }

    /// Feeds the queue's busy state in and returns an action that is now due.
    ///
    /// `busy` covers the queue *and* post-processing: an action must not fire while a
    /// package is still being unpacked.
    pub async fn observe(&self, busy: bool, now: Timestamp) -> Option<PendingAction> {
        let mut state = self.state.write().await;
        if busy {
            if !state.busy {
                state.busy = true;
                state.cycle = state.cycle.saturating_add(1);
            }
            // New work cancels a countdown that was started for the cycle before it.
            state.pending = None;
            return None;
        }
        state.busy = false;
        if state.cycle == 0 || state.completed_cycle >= state.cycle {
            return None;
        }
        let action = state.settings.completion_action;
        if action == CompletionAction::None {
            state.completed_cycle = state.cycle;
            return None;
        }
        if action.is_destructive() && !state.settings.power_actions_allowed {
            // Configured but not approved on this machine: say nothing happens rather than
            // running it, and do not keep re-evaluating the same cycle.
            state.completed_cycle = state.cycle;
            tracing::info!(?action, "completion action skipped: no local approval");
            return None;
        }
        if let Some(pending) = state.pending.clone() {
            if pending.runs_at > now {
                return None;
            }
            state.completed_cycle = state.cycle;
            state.pending = None;
            return Some(pending);
        }
        if !action.is_destructive() {
            // A script needs no countdown; nothing to cancel and nothing to lose.
            state.completed_cycle = state.cycle;
            return Some(PendingAction {
                action,
                runs_at: now,
                cycle: state.cycle,
            });
        }
        let countdown = SignedDuration::from_secs(i64::from(
            state.settings.completion_countdown_seconds.max(1),
        ));
        state.pending = Some(PendingAction {
            action,
            runs_at: now + countdown,
            cycle: state.cycle,
        });
        None
    }

    /// Cancels a running countdown. The cycle counts as handled, so the action does not
    /// start again a second later.
    pub async fn cancel(&self) -> bool {
        let mut state = self.state.write().await;
        if state.pending.take().is_none() {
            return false;
        }
        state.completed_cycle = state.cycle;
        true
    }

    /// Runs a power action through the platform adapter.
    pub async fn execute(&self, action: CompletionAction) -> anyhow::Result<()> {
        match action {
            CompletionAction::Standby => self.adapter.standby().await,
            CompletionAction::Shutdown => self.adapter.shutdown().await,
            CompletionAction::None | CompletionAction::Script => Ok(()),
        }
    }

    pub async fn status(&self, now: Timestamp) -> PowerStatus {
        let state = self.state.read().await;
        let action = state.settings.completion_action;
        PowerStatus {
            capabilities: self.adapter.capabilities(),
            state: state.state,
            action,
            approval_missing: action.is_destructive() && !state.settings.power_actions_allowed,
            pending: state.pending.clone(),
            quiet: state.settings.quiet_hours.is_quiet(&state.timezone, now),
            quiet_until: state.settings.quiet_hours.ends_after(&state.timezone, now),
            notifications_quiet_until: if state.settings.quiet_hours_defer_notifications {
                state.settings.quiet_hours.ends_after(&state.timezone, now)
            } else {
                None
            },
            paused_reason: if state.settings.pause_on_battery
                && state.state.on_battery == Some(true)
            {
                Some("battery")
            } else if state.settings.pause_on_metered && state.state.metered == Some(true) {
                Some("metered")
            } else {
                None
            },
            inhibiting: state.inhibition.is_some(),
            inhibit_failed: state.inhibit_failed,
        }
    }

    /// Keeps the machine awake while `working`, and lets it sleep again when it stops.
    ///
    /// Idempotent: holding an inhibition is the steady state during a download, so the common
    /// call does nothing at all. The guard is re-acquired when the display wish changes,
    /// because the platform decides that when the inhibition is taken, not afterwards.
    ///
    /// Taking an inhibition spawns a platform helper process, and that happens with the lock
    /// released. Holding the write guard across it parked every reader — `status`,
    /// `hold_reason`, `is_quiet`, `defers_postprocess`, called from the REST layer and from
    /// the supervision tick — behind a process spawn. `refresh_state` has the same shape:
    /// probe outside the lock, store inside.
    pub async fn set_inhibited(&self, working: bool) {
        let Some((display, generation)) = ({
            let mut state = self.state.write().await;
            let wanted = working && state.settings.prevent_standby;
            let display = state.settings.prevent_display_standby;
            if let Some(status) = state
                .inhibition
                .as_mut()
                .and_then(crate::adapter::Inhibition::ended)
            {
                tracing::warn!(%status, "the helper that keeps the machine awake ended");
                state.inhibition = None;
                state.inhibit_failed = true;
            }
            if !wanted {
                // Dropping the guard is what releases it. The bumped generation also
                // disowns an acquisition still in flight, so a helper that finishes
                // starting after the queue went idle does not keep the machine awake.
                state.inhibition = None;
                state.inhibit_failed = false;
                state.inhibit_generation = state.inhibit_generation.wrapping_add(1);
                None
            } else if state.inhibition.is_some() && state.inhibits_display == display {
                None
            } else if state.inhibit_failed && state.inhibits_display == display {
                // A platform that cannot do this would otherwise be asked, and warn, every
                // tick.
                None
            } else {
                state.inhibition = None;
                state.inhibits_display = display;
                state.inhibit_generation = state.inhibit_generation.wrapping_add(1);
                Some((display, state.inhibit_generation))
            }
        }) else {
            return;
        };
        let acquired = self.adapter.inhibit(display).await;
        let mut state = self.state.write().await;
        if state.inhibit_generation != generation {
            // The wish changed while the helper was starting: the queue went idle, or the
            // display setting moved, and a later call has already acted on it. That decision
            // is the newer one, so this result is discarded rather than written over it —
            // dropping `acquired` releases whatever the platform handed out.
            return;
        }
        match acquired {
            Ok(inhibition) => {
                state.inhibition = Some(inhibition);
                state.inhibit_failed = false;
            }
            Err(error) => {
                state.inhibit_failed = true;
                tracing::warn!(%error, "the machine could not be kept awake");
            }
        }
    }

    /// The script the completion action should run, if one is configured.
    pub async fn completion_script(&self) -> Option<String> {
        let state = self.state.read().await;
        (state.settings.completion_action == CompletionAction::Script)
            .then(|| state.settings.completion_script.clone())
            .flatten()
    }
}
