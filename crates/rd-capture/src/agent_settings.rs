//! Following what the service has this agent set to: the clipboard pause (RD-1180-01), the
//! shortcuts (RD-1180-03) and the game mode and its switch (RD-1240-19, RD-1240-23).
//!
//! The service holds the settings, so the settings page, MCP, the tray and the `pause`/`resume`
//! commands all switch the same thing. The agent reads them on the five-second cadence of its
//! other polls and hands every change to whoever acts on it through a `watch` channel, which is
//! what applies a change made in the web interface without a restart.
//!
//! With a tray the reading comes with the transfer summary the tray polls anyway (RD-1560-23,
//! [`Reading`]): one request every five seconds instead of two. A run without a tray, or a service
//! whose summary carries no settings, reads them here on their own route as before.
//!
//! A copy is kept beside `capture.json`, so an agent that starts while the service is still
//! coming up -- both start at login -- starts paused when it was paused, instead of delivering
//! whatever is on the clipboard before the first answer arrives.
//!
//! A switch made here (the tray, a shortcut) is in force at once and sent until the service
//! takes it: a poll that answers in between must not switch it back, so while one is waiting the
//! poll is that request instead. Only a refusal ends the wait: the game mode switch needs queue
//! control, which an agent paired without it does not have.

use std::{
    path::{Path, PathBuf},
    time::Instant,
};

use rd_core::{CaptureAgentSettings, CaptureShortcutReport};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::{
    client::{CaptureClient, ServiceRefusal},
    config,
};

/// The cache's file name, beside `capture.json`.
const CACHE_FILE: &str = "agent-settings.json";

/// What the tray and the shortcuts ask of the settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SettingsRequest {
    /// "Pause clipboard watching": switch it to the other state.
    ToggleClipboard,
    /// "Pause while gaming": switch game mode on or off (RD-1240-23).
    ToggleGameMode,
    /// What registering the shortcuts came to, for the settings page.
    Report(CaptureShortcutReport),
}

/// The settings as last stored here, or the defaults when there is no readable copy.
pub(crate) fn load_cached(directory: Option<&Path>) -> CaptureAgentSettings {
    let Some(directory) = directory else {
        return CaptureAgentSettings::default();
    };
    match std::fs::read(directory.join(CACHE_FILE)) {
        Ok(content) => serde_json::from_slice(&content).unwrap_or_else(|error| {
            tracing::warn!(%error, "the stored agent settings do not read; starting from the defaults");
            CaptureAgentSettings::default()
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            CaptureAgentSettings::default()
        }
        Err(error) => {
            tracing::warn!(%error, "the stored agent settings cannot be read; starting from the defaults");
            CaptureAgentSettings::default()
        }
    }
}

/// Stores the settings for the next start. A failure is a log line: the agent still follows the
/// service, it only starts from the defaults next time.
pub(crate) fn store_cached(directory: Option<&Path>, settings: &CaptureAgentSettings) {
    let Some(directory) = directory else {
        return;
    };
    let written = serde_json::to_vec_pretty(settings)
        .map_err(anyhow::Error::new)
        .and_then(|body| {
            std::fs::create_dir_all(directory)?;
            config::write_atomically(directory, CACHE_FILE, &body)
        });
    if let Err(error) = written {
        tracing::warn!(%error, "the agent settings could not be stored for the next start");
    }
}

/// The next call the loop makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Call {
    /// Read the settings.
    Read,
    /// Send the clipboard pause that is waiting; its answer is the settings.
    SendClipboard(bool),
    /// Send the game mode switch that is waiting; its answer is the settings.
    SendGameMode(bool),
}

/// What the summary poll read of the settings, and when it asked (RD-1560-23).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Reading {
    pub(crate) settings: CaptureAgentSettings,
    pub(crate) asked_at: Instant,
}

/// The one rule of the loop: a switch made here waits to be sent, and until the service has it,
/// no reading switches it back.
#[derive(Debug, Default)]
pub(crate) struct Follower {
    clipboard: Option<bool>,
    game_mode: Option<bool>,
    /// When the service last answered a switch. A reading of the summary poll asked before then
    /// may show the state before the switch, and is passed over.
    switch_answered_at: Option<Instant>,
}

impl Follower {
    /// Switches the pause here, now, and queues it for the service. Returns the new settings.
    pub(crate) fn toggle_clipboard(
        &mut self,
        current: &CaptureAgentSettings,
    ) -> CaptureAgentSettings {
        let mut next = current.clone();
        next.clipboard_paused = !current.clipboard_paused;
        self.clipboard = Some(next.clipboard_paused);
        next
    }

    /// Switches game mode here, now, and queues it for the service; switched off, the game mode
    /// task lifts its hold at once. Returns the new settings.
    pub(crate) fn toggle_game_mode(
        &mut self,
        current: &CaptureAgentSettings,
    ) -> CaptureAgentSettings {
        let mut next = current.clone();
        next.game_mode.enabled = !current.game_mode.enabled;
        self.game_mode = Some(next.game_mode.enabled);
        next
    }

    pub(crate) fn next_call(&self) -> Call {
        match (self.clipboard, self.game_mode) {
            (Some(paused), _) => Call::SendClipboard(paused),
            (None, Some(enabled)) => Call::SendGameMode(enabled),
            (None, None) => Call::Read,
        }
    }

    /// The service answered `call` with `answer`; the settings to hold from now on.
    ///
    /// An answer to a send clears the switch only when it is still the one that went out: a
    /// second toggle while the first was on its way is sent next.
    pub(crate) fn answered(
        &mut self,
        call: Call,
        mut answer: CaptureAgentSettings,
    ) -> CaptureAgentSettings {
        self.sent(call);
        if let Some(paused) = self.clipboard {
            answer.clipboard_paused = paused;
        }
        if let Some(enabled) = self.game_mode {
            answer.game_mode.enabled = enabled;
        }
        answer
    }

    /// The summary poll read `reading`; the settings to hold from now on, or `None` when it was
    /// asked before the service answered the last switch and may not know it yet.
    pub(crate) fn read(&mut self, reading: Reading) -> Option<CaptureAgentSettings> {
        if self
            .switch_answered_at
            .is_some_and(|answered| reading.asked_at < answered)
        {
            return None;
        }
        Some(self.answered(Call::Read, reading.settings))
    }

    /// The service refused `call`: the switch it carried is not sent again, and the next reading
    /// shows what the service holds.
    pub(crate) fn refused(&mut self, call: Call) {
        self.sent(call);
    }

    /// Clears the switch `call` carried, while it is still the one waiting.
    fn sent(&mut self, call: Call) {
        if call != Call::Read {
            self.switch_answered_at = Some(Instant::now());
        }
        match call {
            Call::SendClipboard(sent) if self.clipboard == Some(sent) => self.clipboard = None,
            Call::SendGameMode(sent) if self.game_mode == Some(sent) => self.game_mode = None,
            _ => {}
        }
    }
}

/// Whether the service turned a switch down for good, rather than not being reachable: an agent
/// paired without queue control may not switch game mode.
fn turned_down(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<ServiceRefusal>()
        .is_some_and(|refusal| refusal.status() == reqwest::StatusCode::FORBIDDEN)
}

/// Keeps `settings` in step with the service until the agent stops.
///
/// `readings` is the summary poll's hand-over (RD-1560-23): while it is there this loop reads
/// nothing itself and only sends the switches made here; once it ends -- no tray, or a service
/// whose summary carries no settings -- the loop reads on its own five-second cadence again.
pub(crate) async fn follow(
    client: CaptureClient,
    cancellation: CancellationToken,
    settings: watch::Sender<CaptureAgentSettings>,
    mut requests: mpsc::UnboundedReceiver<SettingsRequest>,
    cache: Option<PathBuf>,
    mut readings: Option<mpsc::UnboundedReceiver<Reading>>,
) {
    let mut follower = Follower::default();
    let mut report: Option<CaptureShortcutReport> = None;
    let mut unreachable_logged = false;
    loop {
        let call = follower.next_call();
        if call != Call::Read || readings.is_none() {
            let answer = match call {
                Call::Read => client.agent_settings().await,
                Call::SendClipboard(paused) => client.set_clipboard_paused(paused).await,
                Call::SendGameMode(enabled) => client.set_game_mode_enabled(enabled).await,
            };
            match answer {
                Ok(answer) => {
                    unreachable_logged = false;
                    let next = follower.answered(call, answer);
                    adopt(&settings, next, cache.as_deref());
                }
                Err(error) if call != Call::Read && turned_down(&error) => {
                    tracing::warn!(%error, ?call, "the service turned the switch down; following its settings again");
                    follower.refused(call);
                }
                // Once per outage: the agent keeps what it holds and asks again on the next tick.
                Err(error) if !unreachable_logged => {
                    tracing::warn!(%error, "could not read the agent settings; keeping the last ones");
                    unreachable_logged = true;
                }
                Err(_) => {}
            }
        }
        if let Some(waiting) = report.take()
            && let Err(error) = client.report_shortcuts(&waiting).await
        {
            tracing::debug!(%error, "the shortcut report did not arrive; sending it again");
            report = Some(waiting);
        }
        // With the summary reading, the loop wakes on its own only to send something again.
        let retry = readings.is_none() || follower.next_call() != Call::Read || report.is_some();
        tokio::select! {
            () = cancellation.cancelled() => return,
            () = tokio::time::sleep(config::STATUS_POLL_INTERVAL), if retry => {}
            reading = next_reading(&mut readings) => match reading {
                Some(reading) => {
                    if let Some(next) = follower.read(reading) {
                        adopt(&settings, next, cache.as_deref());
                    }
                }
                None => readings = None,
            },
            Some(request) = requests.recv() => match request {
                SettingsRequest::ToggleClipboard => {
                    let next = follower.toggle_clipboard(&settings.borrow());
                    tracing::info!(paused = next.clipboard_paused, "clipboard watching switched here");
                    adopt(&settings, next, cache.as_deref());
                }
                SettingsRequest::ToggleGameMode => {
                    let next = follower.toggle_game_mode(&settings.borrow());
                    tracing::info!(enabled = next.game_mode.enabled, "game mode switched here");
                    adopt(&settings, next, cache.as_deref());
                }
                // Only the newest one is worth sending.
                SettingsRequest::Report(newest) => report = Some(newest),
            },
        }
    }
}

/// The next reading of the summary poll; never, without one.
async fn next_reading(readings: &mut Option<mpsc::UnboundedReceiver<Reading>>) -> Option<Reading> {
    match readings {
        Some(readings) => readings.recv().await,
        None => std::future::pending().await,
    }
}

/// Holds `next`, telling the watchers and storing it only when something changed.
fn adopt(
    settings: &watch::Sender<CaptureAgentSettings>,
    next: CaptureAgentSettings,
    cache: Option<&Path>,
) {
    let changed = settings.send_if_modified(|held| {
        if *held == next {
            return false;
        }
        *held = next.clone();
        true
    });
    if changed {
        store_cached(cache, &next);
    }
}

#[cfg(test)]
#[path = "agent_settings_tests.rs"]
mod tests;
