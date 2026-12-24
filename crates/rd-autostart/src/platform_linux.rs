use std::{path::Path, process::Command};

use anyhow::{Context, Result, bail};
use directories::BaseDirs;

use super::shell::remove_file_if_present;
use super::{Registration, Target};

pub(super) fn install(registration: &Registration) -> Result<()> {
    ensure_systemctl()?;
    let directory = unit_directory()?;
    std::fs::create_dir_all(&directory)
        .with_context(|| format!("create {}", directory.display()))?;
    let path = directory.join(unit_name(registration.target));
    std::fs::write(&path, render_unit(registration)?)
        .with_context(|| format!("write {}", path.display()))?;
    systemctl(&["daemon-reload"], "reload systemd user units")?;
    systemctl(
        &["enable", unit_name(registration.target)],
        "enable systemd user unit",
    )
}

pub(super) fn remove(target: Target) -> Result<()> {
    let directory = unit_directory()?;
    let path = directory.join(unit_name(target));
    let _ = Command::new("systemctl")
        .args(["--user", "disable", unit_name(target)])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    remove_file_if_present(
        &directory
            .join(format!("{}.wants", target.wanted_by()))
            .join(unit_name(target)),
    )?;
    remove_file_if_present(&path)?;
    let _ = Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    Ok(())
}

/// Whether the unit is enabled: `systemctl --user enable` links it into its target's `.wants`
/// directory, and `remove` takes that link away.
pub(super) fn is_registered(target: Target) -> bool {
    unit_directory().is_ok_and(|directory| {
        directory
            .join(format!("{}.wants", target.wanted_by()))
            .join(unit_name(target))
            .exists()
    })
}

fn unit_directory() -> Result<std::path::PathBuf> {
    BaseDirs::new()
        .map(|paths| paths.config_dir().join("systemd/user"))
        .context("locate systemd user-unit directory")
}

fn unit_name(target: Target) -> &'static str {
    match target {
        Target::Server => "rdownloader.service",
        Target::Capture => "rdownloader-capture.service",
    }
}

/// The unit's text. `install` alone writes it: a unit that is there keeps its text until the
/// autostart is switched on again.
///
/// The service ends with [`RESTART_EXIT_CODE`](crate::RESTART_EXIT_CODE) when it restarts itself
/// to apply a plugin, and only that starts it again: a crash, an ordinary end and
/// `systemctl --user stop` leave it off. The limit gives up on a program that ends so at every
/// start; systemd's own (five starts in ten seconds) is never reached five seconds apart.
/// No `KillMode=`: what the service started ends with it, and the updater leaves the unit
/// (`rd_update::install::user_unit`).
fn render_unit(registration: &Registration) -> Result<String> {
    let after = match registration.target {
        Target::Server => "network-online.target",
        Target::Capture => "graphical-session.target network-online.target",
    };
    let (limit, restart) = match registration.target {
        Target::Server => (
            "StartLimitIntervalSec=300\nStartLimitBurst=10\n",
            format!(
                "RestartForceExitStatus={}\nRestartSec=5\n",
                crate::RESTART_EXIT_CODE
            ),
        ),
        Target::Capture => ("", String::new()),
    };
    Ok(format!(
        "[Unit]\nDescription={}\nAfter={after}\nWants=network-online.target\n{limit}\n[Service]\nType=simple\nWorkingDirectory={}\nExecStart={} {}\nRestart=no\n{restart}StandardOutput=append:{}\nStandardError=append:{}\n\n[Install]\nWantedBy={}\n",
        registration.target.display_name(),
        plain_path(&registration.working_directory)?,
        program(&registration.executable)?,
        registration.target.argument(),
        plain_path(&registration.stdout_path())?,
        plain_path(&registration.stderr_path())?,
        registration.target.wanted_by(),
    ))
}

/// A path as `WorkingDirectory=` and `StandardOutput=append:` read it: to the end of the line,
/// quotes and backslashes as they are, only `%` doubled.
fn plain_path(path: &Path) -> Result<String> {
    let value = text(path)?;
    // White space at the end is cut off, and a backslash there takes the next line along.
    if value.ends_with(|last: char| last.is_whitespace() || last == '\\') {
        bail!("autostart path cannot be represented in a systemd unit");
    }
    Ok(value.replace('%', "%%"))
}

/// The program as `ExecStart=` starts it. systemd refuses a program whose own path holds a quote
/// or a backslash; such a path is an argument of a shell that becomes the program, so the
/// service keeps the process systemd started. The colon keeps `$` as it is.
fn program(path: &Path) -> Result<String> {
    let value = text(path)?;
    let quoted = format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
    );
    Ok(if value.contains(['"', '\'', '\\']) {
        format!(r#":/bin/sh -c "exec \"$0\" \"$@\"" {quoted}"#)
    } else {
        quoted
    })
}

fn text(path: &Path) -> Result<&str> {
    let value = path.to_str().context("autostart path is not Unicode")?;
    if value.contains(char::is_control) {
        bail!("autostart path cannot be represented in a systemd unit");
    }
    Ok(value)
}

fn ensure_systemctl() -> Result<()> {
    let status = Command::new("systemctl")
        .args(["--user", "show-environment"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .context("systemd user services are unavailable; use the portable start script")?;
    if !status.success() {
        bail!("systemd user services are unavailable; use the portable start script");
    }
    Ok(())
}

fn systemctl(arguments: &[&str], operation: &str) -> Result<()> {
    let status = Command::new("systemctl")
        .arg("--user")
        .args(arguments)
        .status()
        .with_context(|| operation.to_owned())?;
    if !status.success() {
        bail!(
            "{operation} failed with {status}; systemd user services may be unavailable, use the portable start script"
        );
    }
    Ok(())
}

#[cfg(test)]
#[path = "platform_linux_tests.rs"]
mod tests;
