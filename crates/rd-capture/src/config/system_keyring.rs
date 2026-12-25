//! The capture token's entry in the system keyring, and when it may be read (RD-1680-03).
//!
//! A read can open a dialog that asks the person to unlock the keyring. That is right once, at
//! the start, and again when the person asks for the link page; the agent's own later looks
//! ([`Ask::Quietly`]) must not open one. So each of them first finds out, without a dialog, whether
//! the keyring is open ([`Door`]) and reads only then:
//!
//! * Linux: `busctl` reads the default collection's `Locked` property from the Secret Service;
//! * Windows: the Credential Manager never asks, so every look reads;
//! * macOS: a short-lived process of this program tries the read with the keychain's dialogs
//!   switched off and answers by its exit code only (`keychain`). After "readable" the agent
//!   reads the token itself, once.
//!
//! The keychain could lock again between that answer and the read, which would then ask. That
//! moment is short and accepted.
//!
//! On Linux the `keyring` crate connects to the Secret Service once per process and remembers a
//! failure. A service that starts after the agent is therefore read by a short-lived process of
//! this program ([`answer_token_read`]), which hands the token over on a pipe.

use std::sync::{Mutex, PoisonError};

use anyhow::Result;

const KEYRING_SERVICE: &str = "rDownloader Capture";
const KEYRING_USER: &str = "capture-token";

/// Who a read is for, which decides whether it may open a dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    /// The start of the agent, a command, or the person who opened the link page.
    Person,
    /// The agent's own later look, which opens no dialog.
    Quietly,
}

/// What a read of the keyring came to.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum KeyringRead {
    Token(String),
    /// The keyring answered and holds no usable token.
    Missing,
    /// Locked, refused or not there: whether it holds a token is not known.
    Closed,
}

/// Whether a read can go ahead without a dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code, reason = "each system constructs its own")]
enum Door {
    /// This system never asks.
    NeverAsks,
    Open,
    /// It answered and holds no entry: there is nothing to read.
    Empty,
    /// Locked, or not known.
    Closed,
}

/// When the agent reads by itself: once for every time the keyring was seen to open. A read that
/// failed although it is open is not repeated, because it may have asked the person.
#[derive(Debug, Default)]
struct Gate {
    used: bool,
}

impl Gate {
    fn lets_through(&mut self, door: Door) -> bool {
        match door {
            Door::NeverAsks => true,
            Door::Open => !std::mem::replace(&mut self.used, true),
            Door::Closed | Door::Empty => {
                self.used = false;
                false
            }
        }
    }
}

/// The running agent's reads of the keyring.
#[derive(Default)]
pub(crate) struct Reader {
    gate: Mutex<Gate>,
}

impl Reader {
    /// Reads the token. Blocks while a dialog is open, so never on a thread of the runtime.
    pub(crate) fn read(&self, ask: Ask) -> KeyringRead {
        match ask {
            Ask::Person => read(),
            Ask::Quietly => self.look(door(), read),
        }
    }

    /// The agent's own look: at most one `read`, and only when `door` lets it through.
    fn look(&self, door: Door, read: impl FnOnce() -> KeyringRead) -> KeyringRead {
        // Not held during the read, which may last as long as a dialog.
        let through = self
            .gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .lets_through(door);
        match door {
            _ if through => read(),
            Door::Empty => KeyringRead::Missing,
            _ => KeyringRead::Closed,
        }
    }
}

/// Puts the token into the keyring.
pub(super) fn store(token: &str) -> Result<()> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
        .and_then(|entry| entry.set_password(token))
        .map_err(anyhow::Error::new)
}

/// Reads the token now, whatever that opens.
pub(super) fn read() -> KeyringRead {
    let result = read_here();
    #[cfg(not(any(windows, target_os = "macos")))]
    if matches!(result, Err(keyring::Error::NoDefaultStore)) {
        return secret_service::read_in_a_new_process();
    }
    classify(result)
}

fn read_here() -> keyring::Result<String> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)?.get_password()
}

/// Tells "not now" from "no token".
fn classify(result: keyring::Result<String>) -> KeyringRead {
    match result {
        Ok(token) if !token.trim().is_empty() => KeyringRead::Token(token),
        Ok(_) | Err(keyring::Error::NoEntry) => KeyringRead::Missing,
        Err(
            error @ (keyring::Error::NoStorageAccess(_)
            | keyring::Error::PlatformFailure(_)
            | keyring::Error::NoDefaultStore),
        ) => {
            tracing::debug!(%error, "the keyring cannot be read now");
            KeyringRead::Closed
        }
        // The keyring answered, and waiting does not change what it holds: link again.
        Err(error) => {
            tracing::warn!(%error, "the capture token in the keyring cannot be used");
            KeyringRead::Missing
        }
    }
}

fn door() -> Door {
    #[cfg(windows)]
    {
        Door::NeverAsks
    }
    #[cfg(target_os = "macos")]
    {
        keychain::door()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        secret_service::door()
    }
}

/// Call early in `main`, before the command line is read. The process [`read`] starts on Linux
/// reads the token here, writes it to its pipe and ends; the one a look starts on macOS answers
/// whether the token can be read and ends.
pub(crate) fn answer_token_read() {
    #[cfg(target_os = "macos")]
    keychain::enter();
    #[cfg(not(any(windows, target_os = "macos")))]
    secret_service::enter();
}

/// macOS: whether the keychain hands out the token without a dialog, asked in a process of its own.
///
/// Whether dialogs are allowed is one setting for the whole process, and macOS takes it over when
/// the process opens the keychain, which then stays open for some seconds. In the agent itself the
/// question and a read for the person would therefore reach into each other.
#[cfg(any(target_os = "macos", test))]
mod keychain {
    use super::{Door, KeyringRead};

    /// The exit codes. Not 0, which any program may end with.
    const EXIT_EMPTY: i32 = 3;
    const EXIT_CLOSED: i32 = 4;
    const EXIT_READABLE: i32 = 5;

    /// The exit code for what the read came to; the token itself goes nowhere.
    pub(super) fn code_of(read: &KeyringRead) -> i32 {
        match read {
            KeyringRead::Token(_) => EXIT_READABLE,
            KeyringRead::Missing => EXIT_EMPTY,
            KeyringRead::Closed => EXIT_CLOSED,
        }
    }

    /// What an exit code says; nothing else than "readable" leads to a read.
    pub(super) fn door_of(code: Option<i32>) -> Door {
        match code {
            Some(EXIT_READABLE) => Door::Open,
            Some(EXIT_EMPTY) => Door::Empty,
            _ => Door::Closed,
        }
    }

    /// The exit code of `command`; nothing when it cannot run or takes longer than `limit`.
    #[cfg(unix)]
    pub(super) fn code_within(
        command: &mut std::process::Command,
        limit: std::time::Duration,
    ) -> Option<i32> {
        let started = std::time::Instant::now();
        let mut child = command.spawn().ok()?;
        loop {
            if let Ok(Some(status)) = child.try_wait() {
                return status.code();
            }
            if started.elapsed() >= limit {
                tracing::debug!("the process that asks the keychain did not answer");
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// The first argument of the process that only answers whether the token can be read.
    #[cfg(target_os = "macos")]
    const QUESTION: &str = "__is-capture-token-readable";

    #[cfg(target_os = "macos")]
    pub(super) fn door() -> Door {
        use std::process::{Command, Stdio};

        let Ok(program) = std::env::current_exe() else {
            return Door::Closed;
        };
        let mut command = Command::new(program);
        command
            .arg(QUESTION)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Without a dialog the keychain answers at once; the limit is for one that does not.
        door_of(code_within(
            &mut command,
            std::time::Duration::from_secs(20),
        ))
    }

    #[cfg(target_os = "macos")]
    pub(super) fn enter() {
        if std::env::args_os()
            .nth(1)
            .is_some_and(|first| first == QUESTION)
        {
            std::process::exit(answer(super::read_here));
        }
    }

    /// The exit code for `read`, made with the keychain's dialogs switched off, or not at all when
    /// they cannot be. They are switched on again after it, so nothing else of this process may
    /// use the keychain meanwhile.
    #[cfg(target_os = "macos")]
    pub(super) fn answer(read: impl FnOnce() -> keyring::Result<String>) -> i32 {
        use security_framework::os::macos::keychain::SecKeychain;

        let Ok(_off) = SecKeychain::disable_user_interaction() else {
            return EXIT_CLOSED;
        };
        code_of(&super::classify(read()))
    }
}

/// Linux: the Secret Service's lock, and the read in a process of its own.
#[cfg(not(any(windows, target_os = "macos")))]
mod secret_service {
    use std::{
        io::{IsTerminal as _, Write as _},
        process::{Command, Stdio},
    };

    use super::{Door, KeyringRead, classify, read_here};

    /// The first argument of the process that only reads the token.
    const READ_ARGUMENT: &str = "__read-capture-token";
    /// Its exit codes beside 0, which comes with the token.
    const EXIT_MISSING: i32 = 3;
    const EXIT_CLOSED: i32 = 4;

    const BUS_NAME: &str = "org.freedesktop.secrets";

    pub(super) fn door() -> Door {
        door_through(busctl)
    }

    /// The default collection's lock, asked through `bus`, which runs one `busctl` command.
    /// Reading a property never opens a dialog.
    pub(super) fn door_through(bus: impl Fn(&[&str]) -> Option<String>) -> Door {
        let alias = bus(&[
            "call",
            BUS_NAME,
            "/org/freedesktop/secrets",
            "org.freedesktop.Secret.Service",
            "ReadAlias",
            "s",
            "default",
        ]);
        // `o "/org/freedesktop/secrets/collection/login"`; "/" when there is none.
        let Some(collection) = alias
            .as_deref()
            .and_then(|answer| answer.trim().strip_prefix("o \"")?.strip_suffix('"'))
            .filter(|path| *path != "/")
        else {
            return Door::Closed;
        };
        let locked = bus(&[
            "get-property",
            BUS_NAME,
            collection,
            "org.freedesktop.Secret.Collection",
            "Locked",
        ]);
        match locked.as_deref().map(str::trim) {
            Some("b false") => Door::Open,
            _ => Door::Closed,
        }
    }

    fn busctl(arguments: &[&str]) -> Option<String> {
        let output = Command::new("busctl")
            .args(["--user", "--timeout=5"])
            .args(arguments)
            .stdin(Stdio::null())
            .output()
            .ok()
            .filter(|output| output.status.success())?;
        String::from_utf8(output.stdout).ok()
    }

    pub(super) fn read_in_a_new_process() -> KeyringRead {
        let output = std::env::current_exe().and_then(|program| {
            Command::new(program)
                .arg(READ_ARGUMENT)
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
        });
        let Ok(output) = output else {
            return KeyringRead::Closed;
        };
        answer_of(output.status.code(), output.stdout)
    }

    pub(super) fn answer_of(code: Option<i32>, stdout: Vec<u8>) -> KeyringRead {
        match (code, String::from_utf8(stdout)) {
            (Some(0), Ok(token)) if !token.trim().is_empty() => KeyringRead::Token(token),
            (Some(EXIT_MISSING), _) => KeyringRead::Missing,
            _ => KeyringRead::Closed,
        }
    }

    pub(super) fn enter() {
        if std::env::args_os()
            .nth(1)
            .is_none_or(|first| first != READ_ARGUMENT)
        {
            return;
        }
        let mut stdout = std::io::stdout();
        // For the agent's pipe only.
        if stdout.is_terminal() {
            std::process::exit(EXIT_CLOSED);
        }
        std::process::exit(match classify(read_here()) {
            KeyringRead::Token(token) => {
                let written = stdout
                    .write_all(token.as_bytes())
                    .and_then(|()| stdout.flush());
                if written.is_ok() { 0 } else { EXIT_CLOSED }
            }
            KeyringRead::Missing => EXIT_MISSING,
            KeyringRead::Closed => EXIT_CLOSED,
        });
    }
}

#[cfg(test)]
#[path = "system_keyring_tests.rs"]
mod tests;
