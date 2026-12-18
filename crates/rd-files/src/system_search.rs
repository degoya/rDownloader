//! What Windows looks up by a bare name, kept to its own `System32` (RD-1590-11): the DLLs the
//! service and the capture agent load ([`search_dlls_in_system32_only`]) and the system programs
//! they start ([`system_program`]). On every other platform the first does nothing; the second
//! is plain path arithmetic and is tested everywhere.
//!
//! The DLL half follows rMail's `rm-platform/src/dll_search.rs` (RM-030-006), copied and
//! adapted: the one `unsafe` call lives in `rd_win32`, the one crate allowed it.

use std::ffi::OsString;
use std::path::PathBuf;

/// From now on only `System32` is searched for a DLL asked for by its bare name; the first thing
/// `rdownloader` and `rdownloader-capture` do, before anything could load one. Elsewhere than on
/// Windows there is nothing to do. What it does not cover: `docs/architecture.md`, "DLLs on
/// Windows".
///
/// # Errors
///
/// Windows refused: the program should not go on unprotected.
pub fn search_dlls_in_system32_only() -> std::io::Result<()> {
    #[cfg(windows)]
    rd_win32::search_system32_only()?;
    Ok(())
}

/// `name` in the `System32` folder of the Windows directory `root` (`SystemRoot`),
/// `C:\Windows` when unknown or empty.
///
/// Never the bare name (security review 2026-09-30, finding 2): Windows looks for a program in the
/// folder of the running executable first, and a portable installation's folder may be writable
/// by every signed-in user, who would have planted the program that runs.
#[must_use]
pub fn system_program(root: Option<OsString>, name: &str) -> PathBuf {
    let root = root
        .filter(|root| !root.is_empty())
        .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    root.join("System32").join(name)
}

#[cfg(test)]
mod tests {
    use super::{search_dlls_in_system32_only, system_program};

    #[test]
    fn the_search_is_narrowed_and_may_be_asked_again() {
        search_dlls_in_system32_only().expect("taken");
        search_dlls_in_system32_only().expect("again");
    }

    #[test]
    fn a_system_program_lies_in_system32_of_the_windows_folder() {
        let found = system_program(Some(r"D:\Win".into()), "shutdown.exe");
        assert_eq!(
            found,
            std::path::Path::new(r"D:\Win")
                .join("System32")
                .join("shutdown.exe")
        );
        for unknown in [None, Some("".into())] {
            assert_eq!(
                system_program(unknown, "shutdown.exe"),
                std::path::Path::new(r"C:\Windows")
                    .join("System32")
                    .join("shutdown.exe")
            );
        }
    }
}
