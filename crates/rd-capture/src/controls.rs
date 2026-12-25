//! What the tray's menu and the system-wide shortcuts ask of the running agent (RD-1100-06,
//! RD-1180-01, RD-1180-03, RD-1240-23, RD-1240-25, RD-1240-27, RD-1240-24, RD-1240-32,
//! RD-1260-08, RD-1390-02, RD-1390-03), and the tasks that carry it out.
//!
//! Every tray command is a [`CaptureCommand`], whether it came from a click or a key press, and
//! [`action`] is the one place that says what each one does. The tray and, on Linux, the
//! shortcut listener only name the command; the agent's tasks act on it, because they hold the
//! token -- the tray never reads the keyring.

use std::sync::Arc;

use rd_core::{CaptureAgentSettings, CaptureCommand};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::{
    activity::QueueRequest,
    agent_settings::{self, SettingsRequest},
    client::CaptureClient,
    clipboard::Delivery,
    self_update,
    server_update::{self, Click},
    supervision::{NoticeSink, supervised},
};

/// Hands every change of the agent's settings to whoever shows them: the tray's check mark, icon
/// and accelerators. A callback for the same reason as `ActivitySink`.
pub(crate) type SettingsSink = Arc<dyn Fn(CaptureAgentSettings) + Send + Sync>;

/// The sending half: held by the tray, or by the shortcut listener when there is no tray.
#[derive(Clone)]
pub(crate) struct Controls {
    pub(crate) queue: mpsc::UnboundedSender<QueueRequest>,
    pub(crate) settings: mpsc::UnboundedSender<SettingsRequest>,
    /// "Hand over clipboard now" and "Hand over clipboard and download" (RD-1540-04).
    pub(crate) hand_over: mpsc::UnboundedSender<Delivery>,
    /// "Install update to X" (RD-1210-03) and "Install updates automatically" (RD-1240-27), from
    /// the tray or a shortcut.
    pub(crate) self_update: mpsc::UnboundedSender<self_update::Request>,
    /// "Install server update" (RD-1240-25) and "Restart server" (RD-1240-32), from the tray or
    /// a shortcut.
    pub(crate) server_update: mpsc::UnboundedSender<server_update::Click>,
}

/// The receiving half, handed to the agent's tasks.
pub(crate) struct Inbox {
    pub(crate) queue: mpsc::UnboundedReceiver<QueueRequest>,
    pub(crate) settings: mpsc::UnboundedReceiver<SettingsRequest>,
    pub(crate) hand_over: mpsc::UnboundedReceiver<Delivery>,
    pub(crate) self_update: mpsc::UnboundedReceiver<self_update::Request>,
    pub(crate) server_update: mpsc::UnboundedReceiver<server_update::Click>,
}

pub(crate) fn channels() -> (Controls, Inbox) {
    let (queue, queue_inbox) = mpsc::unbounded_channel();
    let (settings, settings_inbox) = mpsc::unbounded_channel();
    let (hand_over, hand_over_inbox) = mpsc::unbounded_channel();
    let (self_update, self_update_inbox) = mpsc::unbounded_channel();
    let (server_update, server_update_inbox) = mpsc::unbounded_channel();
    (
        Controls {
            queue,
            settings,
            hand_over,
            self_update,
            server_update,
        },
        Inbox {
            queue: queue_inbox,
            settings: settings_inbox,
            hand_over: hand_over_inbox,
            self_update: self_update_inbox,
            server_update: server_update_inbox,
        },
    )
}

/// What one command does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// Open the web interface in the browser.
    Open,
    /// Open the web interface's About page in the browser (RD-1260-08).
    About,
    /// A request to the queue (RD-1100-06).
    Queue(QueueRequest),
    /// Pause or resume clipboard watching (RD-1180-01).
    ToggleClipboard,
    /// Read the clipboard once and hand its links over (RD-1180-03), to be queued once checked
    /// with [`Delivery::Queue`] (RD-1540-04).
    HandOver(Delivery),
    /// Switch game mode on or off (RD-1240-23).
    ToggleGameMode,
    /// Install the service's offered update, or open its page without the right (RD-1240-25).
    InstallServerUpdate,
    /// Switch the agent's automatic update on or off (RD-1240-27).
    ToggleAutoInstall,
    /// Install the agent's own offered update (RD-1210-03), or say why not (RD-1240-24).
    InstallUpdate,
    /// Restart the service for what waits for the next start (RD-1240-32).
    RestartServer,
    /// Open the agent's own link page in the browser (RD-1390-02); it needs no service, so it
    /// works while the agent is not linked.
    OpenLinkPage,
    /// Switch the agent's start at login (RD-1390-03), which needs no service either.
    ToggleAutostart,
    /// End the agent.
    Quit,
}

pub(crate) fn action(command: CaptureCommand) -> Action {
    match command {
        CaptureCommand::Open => Action::Open,
        CaptureCommand::StartAll => Action::Queue(QueueRequest::Resume),
        CaptureCommand::PauseAll => Action::Queue(QueueRequest::Pause { minutes: None }),
        CaptureCommand::PauseHalfHour => Action::Queue(QueueRequest::Pause { minutes: Some(30) }),
        CaptureCommand::PauseHour => Action::Queue(QueueRequest::Pause { minutes: Some(60) }),
        CaptureCommand::ClipboardWatch => Action::ToggleClipboard,
        CaptureCommand::SendClipboard => Action::HandOver(Delivery::LinkGrabber),
        CaptureCommand::SendClipboardEnqueue => Action::HandOver(Delivery::Queue),
        CaptureCommand::GameMode => Action::ToggleGameMode,
        CaptureCommand::InstallServerUpdate => Action::InstallServerUpdate,
        CaptureCommand::AutoInstall => Action::ToggleAutoInstall,
        CaptureCommand::Quit => Action::Quit,
        CaptureCommand::AddAllFromLinkGrabber => {
            Action::Queue(QueueRequest::AddLinkGrabber { paused: false })
        }
        CaptureCommand::AddAllFromLinkGrabberPaused => {
            Action::Queue(QueueRequest::AddLinkGrabber { paused: true })
        }
        CaptureCommand::InstallUpdate => Action::InstallUpdate,
        CaptureCommand::RestartServer => Action::RestartServer,
        CaptureCommand::About => Action::About,
        CaptureCommand::Link => Action::OpenLinkPage,
        CaptureCommand::Autostart => Action::ToggleAutostart,
    }
}

impl Controls {
    /// Passes the agent's part of an action to its task. `Open`, `About`, `OpenLinkPage`,
    /// `ToggleAutostart` and `Quit` are the caller's: the tray opens, switches and quits on its own
    /// event loop. A task that has stopped is a log line.
    pub(crate) fn pass(&self, action: Action) {
        let sent = match action {
            Action::Queue(request) => self.queue.send(request).is_ok(),
            Action::ToggleClipboard => self.settings.send(SettingsRequest::ToggleClipboard).is_ok(),
            Action::HandOver(delivery) => self.hand_over.send(delivery).is_ok(),
            Action::ToggleGameMode => self.settings.send(SettingsRequest::ToggleGameMode).is_ok(),
            Action::InstallServerUpdate => self
                .server_update
                .send(Click::now(server_update::Request::Install))
                .is_ok(),
            Action::RestartServer => self
                .server_update
                .send(Click::now(server_update::Request::Restart))
                .is_ok(),
            Action::ToggleAutoInstall => self
                .self_update
                .send(self_update::Request::ToggleAutoInstall)
                .is_ok(),
            Action::InstallUpdate => self.self_update.send(self_update::Request::Install).is_ok(),
            Action::Open
            | Action::About
            | Action::OpenLinkPage
            | Action::ToggleAutostart
            | Action::Quit => true,
        };
        if !sent {
            tracing::warn!(
                ?action,
                "the agent's task has stopped; the request was dropped"
            );
        }
    }
}

/// Starts following the agent's settings and, for a tray, forwarding them to it. Returns the
/// receiver the clipboard loop and the shortcuts read. `readings`: what the tray's summary poll
/// reads of them (RD-1560-23), so the follower does not poll on its own.
pub(crate) fn follow_settings(
    background: &mut tokio::task::JoinSet<()>,
    client: &CaptureClient,
    cancellation: &CancellationToken,
    notice: Option<NoticeSink>,
    requests: mpsc::UnboundedReceiver<SettingsRequest>,
    sink: Option<SettingsSink>,
    readings: Option<mpsc::UnboundedReceiver<agent_settings::Reading>>,
) -> watch::Receiver<CaptureAgentSettings> {
    let cache = crate::config::config_directory().ok();
    let (sender, receiver) = watch::channel(agent_settings::load_cached(cache.as_deref()));
    let (task_client, task_cancellation) = (client.clone(), cancellation.clone());
    background.spawn(supervised(
        "the settings poll",
        cancellation.clone(),
        notice,
        async move {
            agent_settings::follow(
                task_client,
                task_cancellation,
                sender,
                requests,
                cache,
                readings,
            )
            .await;
            Ok(())
        },
    ));
    if let Some(sink) = sink {
        background.spawn(forward(receiver.clone(), sink, cancellation.clone()));
    }
    receiver
}

/// Hands the settings to the tray now and on every change.
async fn forward(
    mut settings: watch::Receiver<CaptureAgentSettings>,
    sink: SettingsSink,
    cancellation: CancellationToken,
) {
    loop {
        let current = settings.borrow_and_update().clone();
        sink(current);
        tokio::select! {
            () = cancellation.cancelled() => return,
            changed = settings.changed() => if changed.is_err() { return },
        }
    }
}

/// Carries out the queue requests of a run without a tray, where nothing polls the summary:
/// on Linux, the shortcuts for "Start all", the pauses and the LinkGrabber entries.
pub(crate) async fn serve_queue_requests(
    client: CaptureClient,
    cancellation: CancellationToken,
    mut requests: mpsc::UnboundedReceiver<QueueRequest>,
) {
    loop {
        let request = tokio::select! {
            () = cancellation.cancelled() => return,
            request = requests.recv() => match request {
                Some(request) => request,
                None => return,
            },
        };
        if let Err(error) = crate::activity::carry_out(&client, request).await {
            tracing::warn!(%error, ?request, "the shortcut's queue request was not carried out");
        }
    }
}

#[cfg(test)]
mod tests {
    use rd_core::CaptureCommand;

    use super::{Action, action, channels};
    use crate::{activity::QueueRequest, agent_settings::SettingsRequest, clipboard::Delivery};

    /// A click and a key press are the same command: each one does what its menu entry says.
    #[test]
    fn every_command_does_what_its_menu_entry_says() {
        assert_eq!(action(CaptureCommand::Open), Action::Open);
        assert_eq!(
            action(CaptureCommand::StartAll),
            Action::Queue(QueueRequest::Resume)
        );
        assert_eq!(
            action(CaptureCommand::PauseAll),
            Action::Queue(QueueRequest::Pause { minutes: None })
        );
        assert_eq!(
            action(CaptureCommand::PauseHalfHour),
            Action::Queue(QueueRequest::Pause { minutes: Some(30) })
        );
        assert_eq!(
            action(CaptureCommand::PauseHour),
            Action::Queue(QueueRequest::Pause { minutes: Some(60) })
        );
        assert_eq!(
            action(CaptureCommand::ClipboardWatch),
            Action::ToggleClipboard
        );
        assert_eq!(
            action(CaptureCommand::SendClipboard),
            Action::HandOver(Delivery::LinkGrabber)
        );
        assert_eq!(
            action(CaptureCommand::SendClipboardEnqueue),
            Action::HandOver(Delivery::Queue)
        );
        assert_eq!(action(CaptureCommand::GameMode), Action::ToggleGameMode);
        assert_eq!(
            action(CaptureCommand::InstallServerUpdate),
            Action::InstallServerUpdate
        );
        assert_eq!(
            action(CaptureCommand::AutoInstall),
            Action::ToggleAutoInstall
        );
        assert_eq!(action(CaptureCommand::Quit), Action::Quit);
        assert_eq!(
            action(CaptureCommand::AddAllFromLinkGrabber),
            Action::Queue(QueueRequest::AddLinkGrabber { paused: false })
        );
        assert_eq!(
            action(CaptureCommand::AddAllFromLinkGrabberPaused),
            Action::Queue(QueueRequest::AddLinkGrabber { paused: true })
        );
        assert_eq!(action(CaptureCommand::InstallUpdate), Action::InstallUpdate);
        assert_eq!(action(CaptureCommand::RestartServer), Action::RestartServer);
        assert_eq!(action(CaptureCommand::About), Action::About);
        assert_eq!(action(CaptureCommand::Link), Action::OpenLinkPage);
        assert_eq!(action(CaptureCommand::Autostart), Action::ToggleAutostart);
    }

    #[test]
    fn each_action_reaches_the_task_that_carries_it_out() {
        let (controls, mut inbox) = channels();
        controls.pass(action(CaptureCommand::PauseHour));
        controls.pass(action(CaptureCommand::ClipboardWatch));
        controls.pass(action(CaptureCommand::SendClipboard));
        controls.pass(action(CaptureCommand::SendClipboardEnqueue));
        controls.pass(action(CaptureCommand::AutoInstall));
        controls.pass(action(CaptureCommand::Open));
        controls.pass(action(CaptureCommand::About));
        assert_eq!(
            inbox.queue.try_recv().ok(),
            Some(QueueRequest::Pause { minutes: Some(60) })
        );
        assert_eq!(
            inbox.settings.try_recv().ok(),
            Some(SettingsRequest::ToggleClipboard)
        );
        assert_eq!(inbox.hand_over.try_recv().ok(), Some(Delivery::LinkGrabber));
        // "Hand over clipboard and download" asks for the queue, the plain one does not
        // (RD-1540-04).
        assert_eq!(inbox.hand_over.try_recv().ok(), Some(Delivery::Queue));
        assert!(Delivery::Queue.enqueue());
        assert!(!Delivery::LinkGrabber.enqueue());
        assert_eq!(
            inbox.self_update.try_recv().ok(),
            Some(crate::self_update::Request::ToggleAutoInstall)
        );
        assert!(
            inbox.queue.try_recv().is_err(),
            "Open and About are the caller's own"
        );
        assert!(inbox.settings.try_recv().is_err());
        assert!(inbox.hand_over.try_recv().is_err());
        assert!(inbox.self_update.try_recv().is_err());
        assert!(inbox.server_update.try_recv().is_err());
    }

    /// "Pause while gaming", clicked or pressed, goes to the settings follower, which holds the
    /// token and the switch until the service has it (RD-1240-23).
    #[test]
    fn the_game_mode_switch_reaches_the_settings_task() {
        let (controls, mut inbox) = channels();
        controls.pass(action(CaptureCommand::GameMode));
        assert_eq!(
            inbox.settings.try_recv().ok(),
            Some(SettingsRequest::ToggleGameMode)
        );
    }

    /// "Install server update", clicked or pressed, goes to the server update's task, which holds
    /// the token and decides between installing and opening the update page (RD-1240-25).
    #[test]
    fn the_server_update_reaches_its_task() {
        let (controls, mut inbox) = channels();
        controls.pass(action(CaptureCommand::InstallServerUpdate));
        assert_eq!(
            inbox
                .server_update
                .try_recv()
                .ok()
                .map(|click| click.request),
            Some(crate::server_update::Request::Install)
        );
        assert!(inbox.self_update.try_recv().is_err(), "not the agent's own");
    }

    /// "Restart server", clicked or pressed, goes to the same task, which holds the token and the
    /// reading that says whether a restart is pending (RD-1240-32).
    #[test]
    fn the_server_restart_reaches_the_server_update_task() {
        let (controls, mut inbox) = channels();
        controls.pass(action(CaptureCommand::RestartServer));
        assert_eq!(
            inbox
                .server_update
                .try_recv()
                .ok()
                .map(|click| click.request),
            Some(crate::server_update::Request::Restart)
        );
    }

    /// "Add all from LinkGrabber", clicked or pressed, travels with the queue requests, to the
    /// task that holds the token (RD-1240-07, RD-1240-24); the service refuses an agent without
    /// `capture:queue`, and the notification says so.
    #[test]
    fn adding_from_the_linkgrabber_reaches_the_queue_task() {
        let (controls, mut inbox) = channels();
        controls.pass(action(CaptureCommand::AddAllFromLinkGrabberPaused));
        assert_eq!(
            inbox.queue.try_recv().ok(),
            Some(QueueRequest::AddLinkGrabber { paused: true })
        );
    }

    /// "Install update", clicked or pressed, goes to the agent's own update task, which decides
    /// whether there is anything to install (RD-1240-24).
    #[test]
    fn the_agents_update_reaches_its_task() {
        let (controls, mut inbox) = channels();
        controls.pass(action(CaptureCommand::InstallUpdate));
        assert_eq!(
            inbox.self_update.try_recv().ok(),
            Some(crate::self_update::Request::Install)
        );
        assert!(inbox.server_update.try_recv().is_err(), "not the service's");
    }
}
