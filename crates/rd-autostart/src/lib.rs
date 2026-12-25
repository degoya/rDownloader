//! Per-user autostart registration for the rDownloader binaries, and where an installed build
//! keeps its data.

#![warn(unreachable_pub)]

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

mod entry;
mod installed;
mod launch;
// The `Run` value's command line: written on Windows, tested everywhere.
#[cfg(any(windows, test))]
mod run_value;
pub mod shell;
mod stable_path;

pub use entry::{AutostartState, Removal, command_line_program, same_program};
pub use installed::{INSTALL_KIND_FILE, install_kind, installed_home};
pub use launch::{
    AUTOSTART_FLAG, AutostartLogs, START_SERVICE_COMMAND, enter_autostart, start_beside,
};
pub use stable_path::stable_executable_path;

/// What the service ends with when systemd is to start it again: `rd_update::RESTART_EXIT_CODE`,
/// written into the unit. The two are held equal by a test of the service, which knows both.
pub const RESTART_EXIT_CODE: i32 = 75;

/// One independently installable rDownloader background process.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Target {
    Server,
    Capture,
}

impl Target {
    fn slug(self) -> &'static str {
        match self {
            Self::Server => "rdownloader",
            Self::Capture => "rdownloader-capture",
        }
    }

    /// The name shown in the Windows Run key and the systemd unit's `Description`; a launchd
    /// agent has no such field, so macOS does without it.
    #[cfg(any(windows, target_os = "linux"))]
    fn display_name(self) -> &'static str {
        match self {
            Self::Server => "rDownloader Service",
            Self::Capture => "rDownloader Capture",
        }
    }

    fn argument(self) -> &'static str {
        match self {
            Self::Server => "serve",
            Self::Capture => "run",
        }
    }

    #[cfg(target_os = "macos")]
    fn launchd_label(self) -> &'static str {
        match self {
            Self::Server => "org.rdownloader.service",
            Self::Capture => "org.rdownloader.capture",
        }
    }

    #[cfg(target_os = "linux")]
    fn wanted_by(self) -> &'static str {
        match self {
            Self::Server => "default.target",
            Self::Capture => "graphical-session.target",
        }
    }
}

struct Registration {
    target: Target,
    executable: PathBuf,
    working_directory: PathBuf,
    log_directory: PathBuf,
}

impl Registration {
    fn new(target: Target, executable: &Path) -> Result<Self> {
        if !executable.is_absolute() {
            bail!("autostart executable must be an absolute path");
        }
        // An installed build starts in the user's data folder, as its service would move there
        // anyway; its logs must not land in a program folder it may not write (RD-180-05).
        let working_directory = match installed_home(executable)? {
            Some(home) => home,
            None => executable
                .parent()
                .filter(|path| !path.as_os_str().is_empty())
                .context("autostart executable has no parent directory")?
                .to_owned(),
        };
        let log_directory = working_directory.join("logs");
        std::fs::create_dir_all(&log_directory)
            .with_context(|| format!("create {}", log_directory.display()))?;
        Ok(Self {
            target,
            executable: executable.to_owned(),
            working_directory,
            log_directory,
        })
    }

    fn stdout_path(&self) -> PathBuf {
        self.log_directory
            .join(format!("{}.log", self.target.slug()))
    }

    fn stderr_path(&self) -> PathBuf {
        self.log_directory
            .join(format!("{}.err.log", self.target.slug()))
    }
}

/// Registers `executable` to start for the current user at the next login.
///
/// Registered under [`stable_executable_path`], so a package manager's update does not leave the
/// login entry pointing at the previous version's folder.
pub fn install(target: Target, executable: &Path) -> Result<()> {
    let registration = Registration::new(target, &stable_executable_path(executable))?;
    platform::install(&registration)
}

/// Removes the current user's registration of the copy at `executable` without stopping a running
/// process. An entry that starts another program stays and is named (RD-1680-02).
pub fn remove(target: Target, executable: &Path) -> Result<Removal> {
    let removal = entry::removal(
        platform::entry(target),
        &registered_program(target, executable),
    );
    if removal == Removal::Removed {
        platform::remove(target)?;
    }
    Ok(removal)
}

/// Whether the copy of `target` at `executable` is registered to start at the next login: its
/// `Run` entry on Windows, its launch agent on macOS, its enabled systemd user unit on Linux, and
/// which program that entry starts. The updater asks before it takes a failed MSI update back
/// (RD-180-02), and the capture agent's "Start at login" ticks itself by it (RD-1390-03).
#[must_use]
pub fn state(target: Target, executable: &Path) -> AutostartState {
    entry::state(
        platform::entry(target),
        &registered_program(target, executable),
    )
}

/// The program [`install`] registers for the copy at `executable`: the path a package manager keeps
/// across updates, and for the service on Windows the capture agent beside it.
#[cfg(windows)]
fn registered_program(target: Target, executable: &Path) -> PathBuf {
    let executable = stable_executable_path(executable);
    match target {
        Target::Server => run_value::capture_beside(&executable),
        Target::Capture => executable,
    }
}

#[cfg(not(windows))]
fn registered_program(_target: Target, executable: &Path) -> PathBuf {
    stable_executable_path(executable)
}

#[cfg(test)]
mod tests;

#[cfg(windows)]
#[path = "platform_windows.rs"]
mod platform;

#[cfg(target_os = "linux")]
#[path = "platform_linux.rs"]
mod platform;

#[cfg(target_os = "macos")]
#[path = "platform_macos.rs"]
mod platform;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod platform {
    use anyhow::{Result, bail};

    use super::{Registration, Target};

    pub(super) fn install(_registration: &Registration) -> Result<()> {
        bail!("autostart is not supported on this operating system")
    }

    pub(super) fn remove(_target: Target) -> Result<()> {
        bail!("autostart is not supported on this operating system")
    }

    pub(super) fn entry(_target: Target) -> Option<super::entry::Entry> {
        None
    }
}
