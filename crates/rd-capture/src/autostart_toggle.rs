//! "Start at login" in the tray (RD-1390-03): the agent's own login entry, switched without a
//! shell.
//!
//! The entry is ticked by the real registration (`rd_autostart::state`) and switches it with the
//! `install` and `remove` that `rdownloader-capture autostart install|remove` uses. It is ticked
//! only while the registration starts this copy of the agent (RD-1680-02): one that starts another
//! copy, or a folder that is gone, leaves it clear and says so in its label, and ticking it
//! registers this copy. Beside the service it is hidden, as the agent's own update switch is
//! (`AgentSetup::WithService`): there the service's installer decides what starts at login. A
//! switch that fails leaves the registration, and with it the tick, as it was, and says why in a
//! notification.
//!
//! Apart from `tray.rs`, which compiles on Windows and macOS only: the rules are tested on every
//! host, and the Linux agent's shortcut goes the same way.

use std::path::Path;

use anyhow::{Context, Result};
use rd_autostart::{AutostartState, Target};
use rd_update::agent::AgentSetup;

/// "Start at login" as the tray shows it; English like the rest of the menu (RD-092-05).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[cfg_attr(not(any(windows, target_os = "macos", test)), allow(dead_code))]
pub(crate) struct AutostartEntry {
    pub(crate) label: &'static str,
    pub(crate) checked: bool,
}

/// The entry for a registration in `state`: `None` beside the service, where it is hidden,
/// otherwise ticked by a registration of this copy, with a label that names any other case.
pub(crate) fn autostart_entry(setup: AgentSetup, state: &AutostartState) -> Option<AutostartEntry> {
    (setup != AgentSetup::WithService).then_some(AutostartEntry {
        label: match state {
            AutostartState::Off | AutostartState::On => "Start at login",
            AutostartState::SwitchedOff => "Start at login (switched off in Windows)",
            AutostartState::Elsewhere(_) => "Start at login (set for another folder)",
        },
        checked: *state == AutostartState::On,
    })
}

/// Brings the registration from `state` to `wanted`: `install` for `executable` unless this copy
/// is registered and switched on, `remove` only for a registration of this copy, nothing when it
/// already is as wanted. A click names what it wants, so a registration changed outside the tray
/// is never turned the other way; a shortcut, which shows no tick, wants the opposite of what is.
pub(crate) fn set_autostart(
    wanted: Option<bool>,
    state: &AutostartState,
    executable: &Path,
    install: impl FnOnce(&Path) -> Result<()>,
    remove: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let on = *state == AutostartState::On;
    if wanted.unwrap_or(!on) {
        if !on {
            install(executable)?;
        }
    } else if state.is_this_copy() {
        remove()?;
    }
    Ok(())
}

/// What a switch that went through still has to say: Windows keeps the entry off where the person
/// switched it off there, and only that place switches it on again.
fn note_after(wanted: Option<bool>, state: &AutostartState) -> Option<&'static str> {
    (wanted != Some(false) && *state == AutostartState::SwitchedOff).then_some(
        "Start at login is switched off in Windows; switch it on in Task Manager, Startup apps",
    )
}

/// The setup, this program and its registration as the system has them now; `None` beside the
/// service, where the registration is not even asked for.
fn registration() -> Result<Option<(AgentSetup, std::path::PathBuf, AutostartState)>> {
    let setup = AgentSetup::detect();
    if setup == AgentSetup::WithService {
        return Ok(None);
    }
    let executable = std::env::current_exe().context("locate capture executable")?;
    let state = rd_autostart::state(Target::Capture, &executable);
    Ok(Some((setup, executable, state)))
}

/// The entry for this agent as the system has it now: the tray is built with it, and the health
/// poll reads it again.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(crate) fn current() -> Option<AutostartEntry> {
    let (setup, _, state) = registration().ok().flatten()?;
    autostart_entry(setup, &state)
}

/// "Start at login", chosen in the tray (`wanted`: the tick the click left, which is what the
/// person saw and meant) or by its shortcut (`None`: the opposite of the registration the system
/// has now, since a key press shows no tick). Returns the entry that follows, read again from the
/// system; `None` beside the service, where the entry is hidden and its shortcut switches nothing.
/// A failure is a warning in the log and a notification.
pub(crate) async fn requested(wanted: Option<bool>) -> Option<AutostartEntry> {
    let outcome = match tokio::task::spawn_blocking(move || switch(wanted)).await {
        Ok(outcome) => outcome,
        Err(error) => {
            tracing::warn!(%error, "switching start at login stopped");
            return None;
        }
    };
    match outcome {
        Ok(None) => {
            tracing::info!("installed with the service, whose installer decides; not switching");
            None
        }
        Ok(Some((entry, state))) => {
            tracing::info!(%state, "start at login switched");
            if let Some(note) = note_after(wanted, &state) {
                crate::notify::toast(note.to_owned()).await;
            }
            Some(entry)
        }
        Err(error) => {
            tracing::warn!(error = %format!("{error:#}"), "start at login could not be switched");
            crate::notify::toast(format!("Start at login could not be switched: {error:#}")).await;
            tokio::task::spawn_blocking(current).await.ok().flatten()
        }
    }
}

/// The blocking half of [`requested`]: the registry, `systemctl` and the files they write. Returns
/// the entry and the registration after the switch.
fn switch(wanted: Option<bool>) -> Result<Option<(AutostartEntry, AutostartState)>> {
    let Some((setup, executable, before)) = registration()? else {
        return Ok(None);
    };
    set_autostart(
        wanted,
        &before,
        &executable,
        |path| rd_autostart::install(Target::Capture, path),
        || rd_autostart::remove(Target::Capture, &executable).map(|_| ()),
    )?;
    let state = rd_autostart::state(Target::Capture, &executable);
    Ok(autostart_entry(setup, &state).map(|entry| (entry, state)))
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, path::Path, path::PathBuf};

    use anyhow::bail;
    use rd_autostart::AutostartState;
    use rd_update::{InstallKind, agent::AgentSetup};

    use super::{autostart_entry, note_after, set_autostart};

    const EXECUTABLE: &str = "/opt/rdownloader/rdownloader-capture";

    fn states() -> [AutostartState; 4] {
        [
            AutostartState::Off,
            AutostartState::On,
            AutostartState::SwitchedOff,
            AutostartState::Elsewhere(Some(PathBuf::from("/old/rdownloader-capture"))),
        ]
    }

    /// What the switch does from `state`: the calls it makes.
    fn calls(wanted: Option<bool>, state: &AutostartState) -> Vec<String> {
        let calls = RefCell::new(Vec::new());
        set_autostart(
            wanted,
            state,
            Path::new(EXECUTABLE),
            |path| {
                calls
                    .borrow_mut()
                    .push(format!("install {}", path.display()));
                Ok(())
            },
            || {
                calls.borrow_mut().push("remove".to_owned());
                Ok(())
            },
        )
        .expect("switched");
        calls.into_inner()
    }

    #[test]
    fn beside_the_service_the_entry_is_hidden() {
        for state in states() {
            assert_eq!(autostart_entry(AgentSetup::WithService, &state), None);
        }
    }

    /// Ticked only for this copy, and every other case has a label of its own.
    #[test]
    fn alone_the_entry_shows_whose_the_registration_is() {
        for kind in [
            InstallKind::Portable,
            InstallKind::Msi,
            InstallKind::Homebrew,
        ] {
            let shown = states().map(|state| {
                let entry = autostart_entry(AgentSetup::Alone(kind), &state).expect("shown");
                (entry.checked, entry.label)
            });
            assert_eq!(
                shown,
                [
                    (false, "Start at login"),
                    (true, "Start at login"),
                    (false, "Start at login (switched off in Windows)"),
                    (false, "Start at login (set for another folder)"),
                ],
                "{kind:?}"
            );
        }
    }

    /// The shortcut turns what is: on becomes off, everything else becomes this copy's.
    #[test]
    fn the_shortcut_turns_the_registration() {
        let install = vec![format!("install {EXECUTABLE}")];
        let [off, on, switched_off, elsewhere] = states();
        assert_eq!(calls(None, &off), install);
        assert_eq!(calls(None, &on), ["remove"]);
        assert_eq!(calls(None, &switched_off), install);
        assert_eq!(calls(None, &elsewhere), install);
    }

    /// A click names what it wants: ticking registers this copy also over another one's entry,
    /// clearing removes only this copy's, and what already is as wanted stays untouched.
    #[test]
    fn a_click_brings_what_it_wants() {
        let install = vec![format!("install {EXECUTABLE}")];
        let nothing: Vec<String> = Vec::new();
        let [off, on, switched_off, elsewhere] = states();
        assert_eq!(calls(Some(true), &off), install);
        assert_eq!(calls(Some(true), &on), nothing);
        assert_eq!(calls(Some(true), &elsewhere), install);
        assert_eq!(calls(Some(false), &off), nothing);
        assert_eq!(calls(Some(false), &on), ["remove"]);
        assert_eq!(calls(Some(false), &switched_off), ["remove"]);
        assert_eq!(calls(Some(false), &elsewhere), nothing);
    }

    #[test]
    fn a_failed_switch_is_an_error() {
        let executable = Path::new(EXECUTABLE);
        let refused = set_autostart(
            None,
            &AutostartState::On,
            executable,
            |_| panic!("a registered agent is not installed again"),
            || bail!("access denied"),
        );
        assert!(refused.is_err());
        let refused = set_autostart(
            None,
            &AutostartState::Off,
            executable,
            |_| bail!("systemd user services are unavailable"),
            || panic!("an unregistered agent has nothing to remove"),
        );
        assert!(refused.is_err());
    }

    /// Windows' own switch is the person's: the agent says where it is instead of turning it.
    #[test]
    fn an_entry_windows_keeps_off_is_named() {
        assert!(note_after(Some(true), &AutostartState::SwitchedOff).is_some());
        assert!(note_after(None, &AutostartState::SwitchedOff).is_some());
        assert_eq!(note_after(Some(false), &AutostartState::SwitchedOff), None);
        assert_eq!(note_after(Some(true), &AutostartState::On), None);
    }
}
