//! The `Exec=` line of a Linux desktop entry: writing a program's path into it and reading it back,
//! as the Desktop Entry Specification has both. Pure, so it is tested on every host.
//!
//! Two layers lie over each other. The command line quotes an argument and puts a backslash before
//! `"`, `` ` ``, `$` and the backslash itself, `%%` for a percent sign; and as every value of type
//! string the whole line then escapes its backslashes once more. A dollar sign in a path is
//! therefore `\\$`, a backslash `\\\\`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

/// `path` as the quoted first argument of an `Exec=` line.
pub(super) fn desktop_quote(path: &Path) -> Result<String> {
    let path = path
        .to_str()
        .context("capture executable path is not Unicode")?;
    if path.contains(char::is_control) {
        bail!("capture executable path cannot be represented in a desktop entry");
    }
    let mut quoted = String::from("\"");
    for character in path.chars() {
        match character {
            '"' | '`' | '$' => quoted.extend(['\\', '\\', character]),
            '\\' => quoted.push_str(r"\\\\"),
            '%' => quoted.push_str("%%"),
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    Ok(quoted)
}

/// The program the first `Exec=` line of `entry` starts.
pub(super) fn desktop_program(entry: &str) -> Option<PathBuf> {
    let value = entry.lines().find_map(|line| line.strip_prefix("Exec="))?;
    let command = unescape(value.trim());
    let mut program = String::new();
    let mut quoted = false;
    let mut characters = command.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '"' => quoted = !quoted,
            '\\' if quoted => program.extend(characters.next()),
            '%' => {
                characters.next_if_eq(&'%');
                program.push('%');
            }
            space if space.is_whitespace() && !quoted => break,
            other => program.push(other),
        }
    }
    (!program.is_empty()).then(|| PathBuf::from(program))
}

/// The string value behind its escapes; a backslash that begins none stays, so an entry written
/// with one layer only is read as well.
fn unescape(value: &str) -> String {
    let mut text = String::new();
    let mut characters = value.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            text.push(character);
            continue;
        }
        match characters.next() {
            Some('\\') => text.push('\\'),
            Some('s') => text.push(' '),
            Some('t') => text.push('\t'),
            Some('n') => text.push('\n'),
            Some('r') => text.push('\r'),
            other => {
                text.push('\\');
                text.extend(other);
            }
        }
    }
    text
}
