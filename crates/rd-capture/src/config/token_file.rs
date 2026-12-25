//! `capture.token`: the token on a Unix host whose keyring did not take it, readable by this
//! account only (RD-1190-22), and the one rule that says which copy is the newest (RD-1680-03).
//!
//! While the file is there it holds the newest token, so it is read before the keyring:
//! [`store_token`] removes it once the keyring took a token, and a file that is already there gets
//! the new token first. An interruption at any point leaves the file with the new token, or no
//! file.

use std::path::Path;

use anyhow::{Context, Result};

const TOKEN_FILE: &str = "capture.token";
/// What a new token is written to before it replaces the file.
#[cfg(unix)]
const TEMPORARY: &str = "capture.token.tmp";

/// The token in the file; `None` without one.
pub(super) fn read(directory: &Path) -> Option<String> {
    let path = directory.join(TOKEN_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => Some(text.trim().to_owned()).filter(|token| !token.is_empty()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "the capture token file cannot be read");
            None
        }
    }
}

/// Puts the token in one place and leaves no older copy that is read before it.
///
/// The keyring write is a parameter so both outcomes can be driven in a test without a keyring.
pub(super) fn store_token(
    directory: &Path,
    token: &str,
    into_keyring: impl FnOnce(&str) -> Result<()>,
) -> Result<()> {
    // Only where the token already lies in a file: elsewhere the keyring is tried first, so a
    // host with a working one never has it on disk.
    let in_file = cfg!(unix) && directory.join(TOKEN_FILE).exists();
    if in_file {
        save_fallback_token(directory, token)?;
    }
    match into_keyring(token) {
        Ok(()) => discard_fallback_token(directory),
        Err(error) if in_file => {
            tracing::warn!(%error, "keyring unavailable; the token stays in its private file");
            Ok(())
        }
        Err(error) => save_fallback_token(directory, token)
            .with_context(|| format!("keyring unavailable ({error}); fallback failed")),
    }
}

/// Removes the plaintext token file, if one is there.
pub(super) fn discard_fallback_token(directory: &Path) -> Result<()> {
    let path = directory.join(TOKEN_FILE);
    match std::fs::remove_file(&path) {
        Ok(()) => {
            tracing::info!("removed the plaintext capture token; the keyring holds it now");
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(anyhow::Error::new(error))
            .with_context(|| format!("remove the superseded {}", path.display())),
    }
}

/// Replaces the file as a whole: a reader sees the old token or the new one, never a part.
#[cfg(unix)]
fn save_fallback_token(directory: &Path, token: &str) -> Result<()> {
    let temporary = directory.join(TEMPORARY);
    let replace = || -> Result<()> {
        crate::link_phase::files::write_private(directory, &temporary, token.as_bytes())?;
        rd_files::durable::sync_file(&temporary)?;
        rd_files::durable::rename(&temporary, &directory.join(TOKEN_FILE), super::RELEASE_WAIT)
    };
    let replaced = replace();
    if replaced.is_err() {
        let _ = std::fs::remove_file(&temporary);
    } else {
        rd_files::durable::sync_directory(directory);
    }
    replaced
}

#[cfg(not(unix))]
fn save_fallback_token(_directory: &Path, _token: &str) -> Result<()> {
    anyhow::bail!("operating-system keyring is unavailable")
}
