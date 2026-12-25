//! Whose a login entry is: which program an entry starts, and whether that is this copy of
//! rDownloader (RD-1680-02).
//!
//! Two copies can lie on one machine -- an installed one and a portable one -- and share the names
//! their entries carry. An entry therefore belongs to the copy whose program it starts: only that
//! copy counts as switched on by it and only that copy removes it; the others name it. Everything
//! here is text and paths, compiled and tested on every platform; the platform modules read the
//! entry and write it.

use std::path::{Path, PathBuf};

/// What the current user's login entry says about one copy of a program.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AutostartState {
    /// There is no entry.
    Off,
    /// The entry starts this copy.
    On,
    /// The entry starts this copy, but Windows has it switched off (Task Manager, *Startup apps*).
    SwitchedOff,
    /// The entry starts another program, or one that is not there any more; `None` where the
    /// entry names no program that can be read.
    Elsewhere(Option<PathBuf>),
}

impl AutostartState {
    /// Whether the entry is this copy's, switched off or not.
    #[must_use]
    pub fn is_this_copy(&self) -> bool {
        matches!(self, Self::On | Self::SwitchedOff)
    }
}

impl std::fmt::Display for AutostartState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Off => formatter.write_str("off"),
            Self::On => formatter.write_str("on"),
            Self::SwitchedOff => formatter
                .write_str("registered, but switched off in Windows (Task Manager, Startup apps)"),
            Self::Elsewhere(None) => formatter.write_str("set for another program"),
            Self::Elsewhere(Some(program)) if program.exists() => {
                write!(formatter, "set for another copy: {}", program.display())
            }
            Self::Elsewhere(Some(program)) => write!(
                formatter,
                "set for a program that is not there: {}",
                program.display()
            ),
        }
    }
}

/// What [`remove`](crate::remove) did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Removal {
    /// This copy's entry is gone, or there was none.
    Removed,
    /// The entry starts another program, which is named, and stays.
    Kept(Option<PathBuf>),
}

/// Whether an entry that is there takes effect.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Switch {
    On,
    /// Written but not enabled: a systemd unit without its link.
    #[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
    Off,
    /// Switched off by the person in the system's own list.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    OffInSystem,
}

/// An entry as a platform module read it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Entry {
    /// The program it starts, where one can be read out of it.
    pub(crate) program: Option<PathBuf>,
    pub(crate) switch: Switch,
}

impl Entry {
    fn starts(&self, own: &Path) -> bool {
        self.program
            .as_deref()
            .is_some_and(|program| same_program(program, own))
    }
}

/// The state `entry` means for the copy whose entry would start `own`.
pub(crate) fn state(entry: Option<Entry>, own: &Path) -> AutostartState {
    match entry {
        None
        | Some(Entry {
            switch: Switch::Off,
            ..
        }) => AutostartState::Off,
        Some(entry) if !entry.starts(own) => AutostartState::Elsewhere(entry.program),
        Some(Entry {
            switch: Switch::OffInSystem,
            ..
        }) => AutostartState::SwitchedOff,
        Some(_) => AutostartState::On,
    }
}

/// What removing means for that copy: [`Removal::Kept`] for an entry that is not its own, also
/// one that is written and not enabled.
pub(crate) fn removal(entry: Option<Entry>, own: &Path) -> Removal {
    match entry {
        Some(entry) if !entry.starts(own) => Removal::Kept(entry.program),
        _ => Removal::Removed,
    }
}

/// Whether two paths name the same program: written alike -- on Windows without regard to case and
/// to the kind of separator -- or leading to the same file through links and junctions.
#[must_use]
pub fn same_program(registered: &Path, own: &Path) -> bool {
    if same_text(registered, own, cfg!(windows)) {
        return true;
    }
    match (registered.canonicalize(), own.canonicalize()) {
        (Ok(registered), Ok(own)) => registered == own,
        _ => false,
    }
}

fn same_text(left: &Path, right: &Path, windows: bool) -> bool {
    if !windows {
        return left == right;
    }
    let folded = |path: &Path| path.to_string_lossy().replace('/', "\\").to_lowercase();
    folded(left) == folded(right)
}

/// The program a Windows command line starts: what stands between the first quotes, or without
/// quotes everything up to the first `.exe`, else the first word.
#[must_use]
pub fn command_line_program(command: &str) -> Option<PathBuf> {
    let command = command.trim();
    let program = if let Some(rest) = command.strip_prefix('"') {
        rest.split('"').next()?
    } else {
        // ASCII lower case keeps every byte where it was.
        let end = command
            .to_ascii_lowercase()
            .match_indices(".exe")
            .map(|(start, suffix)| start + suffix.len())
            .find(|end| {
                command[*end..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace)
            });
        match end {
            Some(end) => &command[..end],
            None => command.split_whitespace().next()?,
        }
    };
    (!program.is_empty()).then(|| PathBuf::from(program))
}

/// Whether the value Windows keeps beside a `Run` value of the same name
/// (`Explorer\StartupApproved\Run`) says that it is switched off.
///
/// Microsoft does not document its form. What Task Manager writes is twelve bytes whose first is
/// even while the entry is on (2, 6) and odd while it is off (3), followed by the time it was
/// switched off. It is only read: whether the program starts stays the person's choice there.
#[cfg(any(windows, test))]
pub(crate) fn switched_off_in_windows(approval: Option<&[u8]>) -> bool {
    approval
        .and_then(<[u8]>::first)
        .is_some_and(|first| first % 2 == 1)
}

/// The program a systemd unit starts: the first word of its `ExecStart=`, or the program the shell
/// of `platform_linux::program` becomes.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn unit_program(unit: &str) -> Option<PathBuf> {
    let command = unit
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("ExecStart="))
        .find(|command| !command.trim().is_empty())?;
    let words = unit_words(command.trim_start_matches(['@', '-', ':', '+', '!']));
    let shell =
        matches!(words.as_slice(), [shell, option, ..] if shell == "/bin/sh" && option == "-c");
    words
        .into_iter()
        .nth(if shell { 3 } else { 0 })
        .filter(|program| !program.is_empty())
        .map(PathBuf::from)
}

/// The words of a unit's command line, unquoted, with `%%` as the percent sign it stands for.
#[cfg(any(target_os = "linux", test))]
fn unit_words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut characters = command.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\\' => word.get_or_insert_default().extend(characters.next()),
            '"' | '\'' if quote == Some(character) => quote = None,
            '"' | '\'' if quote.is_none() => {
                quote = Some(character);
                word.get_or_insert_default();
            }
            space if space.is_whitespace() && quote.is_none() => words.extend(word.take()),
            '%' => {
                characters.next_if_eq(&'%');
                word.get_or_insert_default().push('%');
            }
            other => word.get_or_insert_default().push(other),
        }
    }
    words.extend(word);
    words
}

/// The program a launch agent starts: the first of its `ProgramArguments`.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn plist_program(plist: &str) -> Option<PathBuf> {
    let (_, arguments) = plist.split_once("<key>ProgramArguments</key>")?;
    let (arguments, _) = arguments.split_once("</array>")?;
    let (_, program) = arguments.split_once("<string>")?;
    let (program, _) = program.split_once("</string>")?;
    let program = program
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    (!program.is_empty()).then(|| PathBuf::from(program))
}

#[cfg(test)]
#[path = "entry_tests.rs"]
mod tests;
