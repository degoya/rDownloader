//! A path a tool must take as it stands (RD-1670-06).
//!
//! yt-dlp (`-o`) and gallery-dl (`-D`) replace `$NAME`, `${NAME}` and, on Windows, `%NAME%` in the
//! path they are given. A title or a folder that holds such a text then ends up under another
//! name than the one the queue knows, and neither program has a way to escape it (`$$` does not).
//! Both replace once and never look at what they put in, so the whole argument travels in a
//! variable of its own and the command line only names it. Checked against yt-dlp 2026.12.12 and
//! gallery-dl 1.32.23.

use std::{
    ffi::{OsStr, OsString},
    path::Path,
};

use tokio::process::Command;

/// The variable the argument travels in; set for the one command, never for the service.
const VARIABLE: &str = "RDOWNLOADER_OUTPUT";

/// What to put on `command`'s line for `argument`, which names `path`: the argument itself, or,
/// when the tool would replace something in the path, a reference to the variable set to it.
///
/// One per command, for a tool that expands variables in this argument.
#[must_use]
pub fn literal_argument(command: &mut Command, path: &Path, argument: OsString) -> OsString {
    if !holds_a_reference(path.as_os_str()) {
        return argument;
    }
    command.env(VARIABLE, argument);
    OsString::from(format!("${{{VARIABLE}}}"))
}

/// Whether `text` may hold something the tools replace.
fn holds_a_reference(text: &OsStr) -> bool {
    text.as_encoded_bytes()
        .iter()
        .any(|byte| *byte == b'$' || (cfg!(windows) && *byte == b'%'))
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsString, path::Path};

    use super::{VARIABLE, literal_argument};

    fn argument(path: &str) -> (OsString, Option<OsString>) {
        let mut command = tokio::process::Command::new("tool");
        let argument = literal_argument(&mut command, Path::new(path), OsString::from(path));
        let set = command
            .as_std()
            .get_envs()
            .find(|(name, _)| *name == VARIABLE)
            .and_then(|(_, value)| value.map(OsString::from));
        (argument, set)
    }

    #[test]
    fn an_ordinary_path_is_the_argument_itself() {
        assert_eq!(argument("/d/one"), (OsString::from("/d/one"), None));
    }

    #[test]
    fn a_path_with_a_reference_travels_in_the_variable() {
        for path in ["/d/$HOME", "/d/${HOME} x", "/d/$$HOME", "/$d/one"] {
            assert_eq!(
                argument(path),
                (
                    OsString::from("${RDOWNLOADER_OUTPUT}"),
                    Some(OsString::from(path))
                )
            );
        }
        let (percent, _) = argument("/d/%PATH%");
        assert_eq!(percent != "/d/%PATH%", cfg!(windows));
    }
}
