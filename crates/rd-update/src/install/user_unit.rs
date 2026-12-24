//! The systemd user unit a program runs as, and how an update gets along with it (RD-1650-07).
//!
//! systemd ends everything in a unit's control group once the unit's program ends, the updater
//! included, which was started by it. So a program that is the main process of a user unit
//! ([`UserUnit::own`]) starts its updater in a scope of its own ([`UserUnit::launch_beside`],
//! `systemd-run --user --scope`): the scope's process is the updater itself, in the environment
//! and with the output it would have had as a child. Where no scope can be made, the updater is
//! started as a child only if the unit leaves its children alone (`KillMode=process`); otherwise
//! it is not started, and the update fails before anything was stopped or changed.
//!
//! The updater learns the unit's name from [`UNIT_ENV`] ([`UserUnit::handed`]) and starts the
//! service through systemd again, so the new version is the unit's program as the old one was:
//! `systemctl --user stop` ends it, and its own restart comes back.
//!
//! Without systemd, under the system's own service manager and in a program somebody started by
//! hand there is no such unit, and everything is a plain child process as before. Compiles on
//! every platform; only Linux ever finds a unit.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use anyhow::{Context, Result, bail};
use rd_files::NoConsoleWindow as _;

use super::process;

/// The process systemd started for the unit (`systemd.exec(5)`); a child inherits the variable,
/// and with it the number of another process.
pub(crate) const EXEC_PID_ENV: &str = "SYSTEMD_EXEC_PID";
/// The unit's name, from the program that starts an updater to that updater.
pub(crate) const UNIT_ENV: &str = "RDOWNLOADER_USER_UNIT";

/// A user unit by its name, and the programs that speak to its service manager.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UserUnit {
    name: String,
    systemctl: PathBuf,
    systemd_run: PathBuf,
}

/// What the service manager says about a unit.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct UnitState {
    active: String,
    sub: String,
    main_pid: u32,
}

impl UnitState {
    /// The answer of `systemctl show`, one `Name=value` a line.
    pub(crate) fn parse(answer: &str) -> Self {
        let mut state = Self::default();
        for (name, value) in answer.lines().filter_map(|line| line.split_once('=')) {
            match name {
                "ActiveState" => state.active = value.trim().to_owned(),
                "SubState" => state.sub = value.trim().to_owned(),
                "MainPID" => state.main_pid = value.trim().parse().unwrap_or(0),
                _ => {}
            }
        }
        state
    }

    /// How the unit's program ended, or `None` while it runs or nothing is known. One that waits
    /// for systemd to start it again has ended too.
    pub(crate) fn ended(&self) -> Option<String> {
        (matches!(self.active.as_str(), "failed" | "inactive")
            || self.sub.starts_with("auto-restart"))
        .then(|| format!("unit {}, {}", self.active, self.sub))
    }
}

impl UserUnit {
    fn named(name: &str) -> Option<Self> {
        let plain = name.len() < 256
            && !name.starts_with(['-', '.'])
            && name.len() > ".service".len()
            && name.ends_with(".service")
            && name.chars().all(|character| {
                character.is_ascii_alphanumeric() || ":-_.\\@".contains(character)
            });
        plain.then(|| Self {
            name: name.to_owned(),
            systemctl: PathBuf::from("systemctl"),
            systemd_run: PathBuf::from("systemd-run"),
        })
    }

    /// The user unit this process is the main process of.
    #[must_use]
    pub fn own() -> Option<Self> {
        let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok()?;
        Self::read(|name| std::env::var_os(name), std::process::id(), &cgroup)
    }

    /// [`Self::own`] for the process `pid` with the environment `lookup` reads, in `cgroup`
    /// (`/proc/self/cgroup`).
    pub(crate) fn read(
        lookup: impl Fn(&str) -> Option<OsString>,
        pid: u32,
        cgroup: &str,
    ) -> Option<Self> {
        let started = lookup(EXEC_PID_ENV)?.to_str()?.parse::<u32>().ok()?;
        if started != pid {
            return None;
        }
        let path = cgroup.lines().find_map(|line| {
            line.strip_prefix("0::")
                .filter(|path| *path != "/")
                .or_else(|| line.split_once(":name=systemd:").map(|(_, path)| path))
        })?;
        let mut parts = path.rsplit('/');
        let unit = Self::named(parts.next()?)?;
        // Below the user's own service manager; a unit of the system's is not ours to start.
        parts
            .any(|part| part.starts_with("user@") && part.ends_with(".service"))
            .then_some(unit)
    }

    /// The unit the service this updater was started by ran as.
    #[must_use]
    pub fn handed() -> Option<Self> {
        Self::named(std::env::var_os(UNIT_ENV)?.to_str()?)
    }

    /// This unit with stand-ins for the two programs, which are shell scripts.
    #[cfg(all(test, unix))]
    pub(crate) fn with_programs(name: &str, folder: &Path) -> Option<Self> {
        Self::named(name).map(|unit| Self {
            systemctl: folder.join("systemctl"),
            systemd_run: folder.join("systemd-run"),
            ..unit
        })
    }

    /// Starts `program` so that it outlives this unit; see the module documentation.
    ///
    /// # Errors
    ///
    /// When no scope can be made and the unit would take the program down with it, or when the
    /// start fails.
    pub(crate) fn launch_beside(
        &self,
        program: &Path,
        args: &[&OsStr],
        cwd: &Path,
        log: &Path,
    ) -> Result<Child> {
        let mut command = if let Some(options) = self.scope_options() {
            let mut all: Vec<&OsStr> = options.iter().map(OsStr::new).collect();
            all.push(program.as_os_str());
            all.extend(args);
            process::detached(&self.systemd_run, &all, cwd, log, log)?
        } else if self.leaves_children_alone() {
            process::detached(program, args, cwd, log, log)?
        } else {
            bail!(
                "{} would end the updater together with the service, and systemd-run --user \
                 --scope does not answer; nothing was changed",
                self.name
            );
        };
        command.env(UNIT_ENV, &self.name);
        process::start_detached(command)
    }

    /// What `systemd-run` takes before the program, once it has made a scope with exactly that;
    /// `None` when it makes none. From systemd 254 on it may replace `$` in the arguments unless
    /// told not to, and before that it does not know the option.
    fn scope_options(&self) -> Option<Vec<&'static str>> {
        let options = |extra: &[&'static str]| {
            let mut all = vec!["--user", "--scope", "--quiet", "--collect"];
            all.extend(extra);
            all.push("--");
            all
        };
        [options(&["--expand-environment=no"]), options(&[])]
            .into_iter()
            .find(|options| {
                Command::new(&self.systemd_run)
                    .args(options)
                    .arg("true")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .no_console_window()
                    .status()
                    .is_ok_and(|status| status.success())
            })
    }

    fn leaves_children_alone(&self) -> bool {
        self.show("KillMode")
            .is_ok_and(|answer| matches!(answer.trim(), "KillMode=process" | "KillMode=none"))
    }

    /// Starts the unit, and returns once systemd has started its program.
    ///
    /// # Errors
    ///
    /// When systemd does not start it.
    pub fn start(&self) -> Result<()> {
        self.control(&["start", &self.name]).map(drop)
    }

    /// Stops the unit, and returns once it is off: also when its program ended already and
    /// systemd is about to start it again.
    ///
    /// # Errors
    ///
    /// When systemd does not stop it.
    pub fn stop(&self) -> Result<()> {
        self.control(&["stop", &self.name]).map(drop)
    }

    /// What the unit does now; nothing known when systemd does not say.
    pub(crate) fn state(&self) -> UnitState {
        self.show("ActiveState,SubState,MainPID")
            .map(|answer| UnitState::parse(&answer))
            .unwrap_or_default()
    }

    fn show(&self, properties: &str) -> Result<String> {
        self.control(&["show", "--property", properties, &self.name])
    }

    fn control(&self, args: &[&str]) -> Result<String> {
        let output = Command::new(&self.systemctl)
            .arg("--user")
            .args(args)
            .stdin(Stdio::null())
            .no_console_window()
            .output()
            .context("start systemctl")?;
        if !output.status.success() {
            bail!(
                "systemctl --user {} ended with {}: {}",
                args.join(" "),
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

/// Keeps the unit the service ran as off while the updater switches the files: one that starts
/// its program again whenever it ends (`Restart=always`) would start it in the middle of that.
pub fn hold_back() {
    if let Some(unit) = UserUnit::handed()
        && let Err(error) = unit.stop()
    {
        tracing::warn!(error = %format!("{error:#}"), "the service ended; its unit was not stopped");
    }
}

/// Continues this process as `program` with the same arguments, when it is the main process of a
/// user unit: a child in its place would end together with it. Returns only where there is no
/// such unit; the caller then starts a child.
///
/// # Errors
///
/// When the program cannot be started.
#[cfg_attr(not(unix), allow(unused_variables))]
pub fn continue_as(program: &Path) -> Result<()> {
    #[cfg(unix)]
    if UserUnit::own().is_some() {
        use std::os::unix::process::CommandExt as _;
        let error = Command::new(program)
            .args(std::env::args_os().skip(1))
            .exec();
        return Err(error).with_context(|| format!("start {}", program.display()));
    }
    Ok(())
}

/// The service as the updater started it.
#[derive(Debug)]
pub enum Started {
    /// A child process of the updater.
    Process(Child),
    /// The program of its unit, started by systemd.
    Unit(UserUnit),
}

impl Started {
    /// How the program ended, or `None` while it runs.
    pub fn ended(&mut self) -> Option<String> {
        match self {
            Self::Process(child) => child
                .try_wait()
                .ok()
                .flatten()
                .map(|status| status.to_string()),
            Self::Unit(unit) => unit.state().ended(),
        }
    }

    /// Whether `pid` is the started program.
    #[must_use]
    pub fn is(&self, pid: u32) -> bool {
        match self {
            Self::Process(child) => child.id() == pid,
            Self::Unit(unit) => pid != 0 && unit.state().main_pid == pid,
        }
    }

    /// Ends the program whatever it is doing, and returns once it is gone.
    pub fn end(&mut self) {
        match self {
            Self::Process(child) => {
                let _ = child.kill();
                let _ = child.wait();
            }
            Self::Unit(unit) => {
                if let Err(error) = unit.stop() {
                    tracing::warn!(error = %format!("{error:#}"), "the service's unit was not stopped");
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "user_unit_tests.rs"]
mod tests;
