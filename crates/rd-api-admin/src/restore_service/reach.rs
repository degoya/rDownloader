//! How far a restore step may look for the folders a backup or a request names (RD-1720-06).
//!
//! Windows opens a path on another computer with the service's own account, as soon as anybody asks
//! whether it is there. Somebody signed in may name such a folder; the setup assistant's restore
//! runs before anybody has signed in, so it looks at this machine's drives only and names the rest.

use rd_files::ProtectedDirectory;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Reach {
    /// Somebody signed in asks.
    Everywhere,
    /// Nobody has signed in yet.
    ThisMachine,
}

impl Reach {
    /// Whether `path` may be looked at, made or resolved; judged by its form alone.
    pub(crate) fn allows(self, path: &str) -> bool {
        self == Self::Everywhere || !cfg!(windows) || on_a_drive(path)
    }

    /// The protected directories that may be resolved; one a backup names may lie anywhere.
    pub(crate) fn protected(self, mut all: Vec<ProtectedDirectory>) -> Vec<ProtectedDirectory> {
        all.retain(|directory| self.allows(&directory.path.to_string_lossy()));
        all
    }
}

/// Whether a Windows path begins with a drive letter. Everything else counts as elsewhere: shares,
/// and the `\\?\` and `\\.\` forms, which can name one as well.
fn on_a_drive(path: &str) -> bool {
    matches!(path.trim().as_bytes(), [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_drive_letter_is_this_machine() {
        for here in [r"C:\Downloads", "d:/downloads", r" E:\ "] {
            assert!(on_a_drive(here), "{here}");
        }
        for elsewhere in [
            r"\\host\share",
            "//host/share",
            r"\/host\share",
            r"  \\host\share",
            r"\\?\UNC\host\share",
            r"\\.\UNC\host\share",
            r"\\?\C:\Downloads",
            r"\??\UNC\host\share",
            r"C:relative",
            r"\Downloads",
            "",
        ] {
            assert!(!on_a_drive(elsewhere), "{elsewhere}");
        }
    }

    #[test]
    fn a_step_of_somebody_signed_in_may_look_everywhere() {
        assert!(Reach::Everywhere.allows(r"\\host\share"));
        assert_eq!(Reach::ThisMachine.allows(r"\\host\share"), !cfg!(windows));
    }
}
