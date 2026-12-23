//! Asking the router for a new address when free downloads are stuck behind an IP limit
//! (RD-094-04).
//!
//! Hosters that limit anonymous downloads do so per address, so the only way past is a
//! different address. What that takes is specific to the router, which is why this runs a
//! script the operator writes rather than trying to speak to the router itself — the same
//! sandbox post-processing scripts already run in.
//!
//! The attempt is deliberately conservative. It holds the queue rather than racing it, it
//! never interrupts a running transfer unless it was told it may, and it keeps its distance
//! from the previous attempt: reconnecting in a loop against a hoster that is simply refusing
//! achieves nothing and looks like abuse from the other end.

use std::{sync::Arc, time::Duration};

use rd_core::{DownloadId, DownloadState, Timestamp};
use serde::Serialize;
use tokio::sync::RwLock;
use utoipa::ToSchema;

use crate::{
    AppState,
    reconnect_decision::{ReconnectInputs, ReconnectVerdict, evaluate},
};

/// Checked every fifteen seconds. An IP block lasts minutes at least, so there is nothing to
/// gain from looking more often, and the check costs one settings read.
const TICK: Duration = Duration::from_secs(15);

/// How long the release waits for the paused transfers to have written their last checkpoint and
/// their state, all of them together, and how often it looks.
const SETTLE: Duration = Duration::from_secs(10);
const SETTLE_POLL: Duration = Duration::from_millis(100);

/// Where the last attempt got to, so the interface can say what is happening.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReconnectPhase {
    #[default]
    Idle,
    /// The queue is held and running transfers are being let go of.
    Draining,
    /// The script is running.
    Running,
    /// The script is done; waiting for the address to actually change.
    WaitingForAddress,
}

/// What happened last time.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct ReconnectAttempt {
    pub at: Timestamp,
    pub success: bool,
    pub old_address: Option<String>,
    pub new_address: Option<String>,
    pub error: Option<String>,
}

/// The reconnect state, as the interface sees it.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct ReconnectStatus {
    pub enabled: bool,
    pub phase: ReconnectPhase,
    pub last: Option<ReconnectAttempt>,
    /// Earliest time another attempt may run.
    pub next_allowed_at: Option<Timestamp>,
    /// Hosters currently held back by an address limit.
    pub blocked_hosts: Vec<BlockedHost>,
}

#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct BlockedHost {
    pub host: String,
    pub until: Timestamp,
}

#[derive(Debug, Default)]
struct State {
    phase: ReconnectPhase,
    last: Option<ReconnectAttempt>,
    last_attempt_at: Option<Timestamp>,
    /// The transfers paused for the attempt under way, which are the ones it resumes. Kept here
    /// and not in the attempt, which is dropped where it stands when its time is up.
    paused: Vec<DownloadId>,
}

/// Cloneable handle of the reconnect loop.
#[derive(Clone, Debug, Default)]
pub struct ReconnectService {
    state: Arc<RwLock<State>>,
}

impl ReconnectService {
    /// Starts the watcher, which ends with the stop (RD-1560-08).
    pub fn start(&self, app: AppState) {
        let service = self.clone();
        let shutdown = app.runtime.shutdown.clone();
        crate::background::supervised("reconnect_watcher", async move {
            let mut ticks = crate::background::Ticks::new(Duration::ZERO, TICK, shutdown);
            while ticks.next().await {
                if let Err(error) = service.tick(&app).await {
                    tracing::warn!(%error, "the reconnect watcher failed");
                }
            }
        });
    }

    async fn tick(&self, app: &AppState) -> anyhow::Result<()> {
        // Never two at once: the second would hold a queue the first already released.
        if self.state.read().await.phase != ReconnectPhase::Idle {
            return Ok(());
        }
        let settings = match crate::settings_store::stored_settings(&app.database).await {
            Ok(settings) => settings,
            Err(error) => anyhow::bail!("{}", error.message()),
        };
        if !settings.reconnect_enabled {
            return Ok(());
        }
        let downloads = app.database.list_downloads().await?;
        let timezone = rd_limits::parse_timezone(&settings.bandwidth_timezone)
            .unwrap_or_else(|_| rd_limits::default_timezone());
        let inputs = ReconnectInputs {
            enabled: settings.reconnect_enabled,
            has_script: settings
                .reconnect_script
                .as_deref()
                .is_some_and(|name| !name.trim().is_empty()),
            windows: &settings.reconnect_windows,
            timezone,
            min_interval_minutes: settings.reconnect_min_interval_minutes,
            last_attempt: self.state.read().await.last_attempt_at,
            abort_active: settings.reconnect_abort_active,
            now: Timestamp::now(),
        };
        if evaluate(&inputs, &downloads) != ReconnectVerdict::Go {
            return Ok(());
        }
        self.run(app, &settings).await;
        Ok(())
    }

    /// Runs one attempt, whatever the outcome. Also the manual trigger's entry point.
    pub async fn run(&self, app: &AppState, settings: &crate::dto::SettingsResponse) {
        {
            let mut state = self.state.write().await;
            state.phase = ReconnectPhase::Draining;
            state.last_attempt_at = Some(Timestamp::now());
        }
        let timeout = Duration::from_secs(u64::from(settings.reconnect_timeout_seconds));
        // The whole attempt is bounded, not just the script: a router that comes back without
        // a new address would otherwise hold the queue indefinitely.
        let outcome = tokio::time::timeout(timeout, self.attempt(app, settings))
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("the reconnect did not finish in time")));

        // Whatever happened, the queue is released and anything paused for this is resumed;
        // how many is said in the line that reports the attempt (API-05).
        let resumed = self.release(app).await;
        let attempt = match outcome {
            Ok((old, new)) => {
                app.scheduler.clear_host_blocks();
                // The reconnect itself succeeded; a requeue that failed is said as such rather
                // than as "requeued 0", which hid a database error (audit Q2).
                match app.scheduler.requeue_ip_blocked().await {
                    Ok(requeued) => tracing::info!(?old, ?new, requeued, resumed, "reconnected"),
                    Err(error) => tracing::warn!(
                        ?old,
                        ?new,
                        resumed,
                        error = %format!("{error:#}"),
                        "reconnected, but the downloads held back by the address block were not requeued"
                    ),
                }
                ReconnectAttempt {
                    at: Timestamp::now(),
                    success: true,
                    old_address: old,
                    new_address: new,
                    error: None,
                }
            }
            Err(error) => {
                let error = format!("{error:#}");
                tracing::warn!(%error, resumed, "the reconnect failed");
                ReconnectAttempt {
                    at: Timestamp::now(),
                    success: false,
                    old_address: None,
                    new_address: None,
                    error: Some(error),
                }
            }
        };
        {
            let mut state = self.state.write().await;
            state.phase = ReconnectPhase::Idle;
            state.last = Some(attempt.clone());
        }
        broadcast(app, &attempt).await;
    }

    /// The attempt itself: note the address, run the script, wait for it to change.
    async fn attempt(
        &self,
        app: &AppState,
        settings: &crate::dto::SettingsResponse,
    ) -> anyhow::Result<(Option<String>, Option<String>)> {
        app.scheduler
            .set_network_hold(rd_scheduler::HoldSource::Reconnect, Some("reconnect"))
            .await;
        self.pause_transfers(app, settings).await?;

        let before = crate::reconnect_ip::public_address(&settings.reconnect_ip_check_urls).await;
        self.set_phase(ReconnectPhase::Running).await;
        let name = settings
            .reconnect_script
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| anyhow::anyhow!("no reconnect script is configured"))?;
        let ok = app
            .queue
            .extraction
            .run_named_script(
                name,
                &rd_extract::StandaloneScript {
                    kind: "reconnect".to_owned(),
                    package_name: "reconnect".to_owned(),
                    ..rd_extract::StandaloneScript::default()
                },
            )
            .await?;
        anyhow::ensure!(ok, "the reconnect script reported failure");

        self.set_phase(ReconnectPhase::WaitingForAddress).await;
        let after = crate::reconnect_ip::wait_for_change(
            &settings.reconnect_ip_check_urls,
            before.as_deref(),
        )
        .await;
        Ok((before, after))
    }

    /// Pauses what a dropped connection would otherwise break, and remembers what it paused.
    async fn pause_transfers(
        &self,
        app: &AppState,
        settings: &crate::dto::SettingsResponse,
    ) -> anyhow::Result<()> {
        if !settings.reconnect_abort_active {
            return Ok(());
        }
        for file in app.database.list_downloads().await? {
            if matches!(
                file.state,
                DownloadState::Downloading | DownloadState::Resolving
            ) {
                // Noted first: a timeout may end this between the pause and the next line.
                self.state.write().await.paused.push(file.id);
                // Paused rather than cancelled: a resumable transfer picks up where it left off.
                if let Err(error) = app.scheduler.pause_for_reconnect(file.id).await {
                    tracing::warn!(
                        download = %file.id,
                        error = %format!("{error:#}"),
                        "a transfer could not be paused for the reconnect"
                    );
                }
            }
        }
        Ok(())
    }

    /// Releases the hold and resumes what was paused for the attempt, and nothing else: a file
    /// somebody paused stays paused (RD-1620-16), also one paused meanwhile (RD-1630-06).
    async fn release(&self, app: &AppState) -> usize {
        app.scheduler
            .set_network_hold(rd_scheduler::HoldSource::Reconnect, None)
            .await;
        let paused = std::mem::take(&mut self.state.write().await.paused);
        let deadline = tokio::time::Instant::now() + SETTLE;
        let mut resumed = 0;
        for id in paused {
            if !settled_as_paused(app, id, deadline).await {
                continue;
            }
            match app.scheduler.resume_after_reconnect(id).await {
                Ok(true) => resumed += 1,
                Ok(false) => {}
                Err(error) => tracing::warn!(
                    download = %id,
                    error = %format!("{error:#}"),
                    "a transfer paused for the reconnect could not be resumed"
                ),
            }
        }
        app.scheduler.keep_reconnect_pauses().await;
        resumed
    }

    async fn set_phase(&self, phase: ReconnectPhase) {
        self.state.write().await.phase = phase;
    }

    /// The state the interface reads.
    pub async fn status(
        &self,
        app: &AppState,
        settings: &crate::dto::SettingsResponse,
    ) -> ReconnectStatus {
        let state = self.state.read().await;
        let next_allowed_at = state.last_attempt_at.map(|last| {
            last + rd_core::SignedDuration::from_mins(i64::from(
                settings.reconnect_min_interval_minutes,
            ))
        });
        ReconnectStatus {
            enabled: settings.reconnect_enabled,
            phase: state.phase,
            last: state.last.clone(),
            next_allowed_at,
            blocked_hosts: app
                .scheduler
                .blocked_hosts()
                .into_iter()
                .map(|(host, until)| BlockedHost { host, until })
                .collect(),
        }
    }

    /// Whether an attempt is in flight, so the manual trigger can refuse a second one.
    pub async fn busy(&self) -> bool {
        self.state.read().await.phase != ReconnectPhase::Idle
    }
}

/// Whether a transfer asked to pause has done so. The request returns before the transfer has
/// stopped, so an attempt that fails at once finds it still running; one that finished, or that
/// somebody cancelled or resumed meanwhile, is left as it is.
async fn settled_as_paused(app: &AppState, id: DownloadId, deadline: tokio::time::Instant) -> bool {
    loop {
        match app.database.get_download(id).await {
            Ok(Some(file)) => match file.state {
                DownloadState::Paused => return true,
                DownloadState::Downloading | DownloadState::Resolving => {}
                _ => return false,
            },
            Ok(None) | Err(_) => return false,
        }
        if tokio::time::Instant::now() >= deadline {
            tracing::warn!(download = %id, "a transfer paused for the reconnect has not stopped");
            return false;
        }
        tokio::time::sleep(SETTLE_POLL).await;
    }
}

async fn broadcast(app: &AppState, attempt: &ReconnectAttempt) {
    app.database.broadcast(rd_core::EventEnvelope::new(
        rd_core::EventKind::ReconnectChanged,
        serde_json::json!({
            "success": attempt.success,
            "old_address": attempt.old_address,
            "new_address": attempt.new_address,
            "error": attempt.error,
        }),
    ));
}
