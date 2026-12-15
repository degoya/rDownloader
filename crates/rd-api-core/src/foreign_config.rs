//! The configuration files of SABnzbd and NZBGet, read for an import (RD-1590-02, RD-1590-04).
//!
//! A person coming from either program hands in `sabnzbd.ini`, a SABnzbd backup
//! (`sabnzbd_backup_*.zip`, of which only `sabnzbd.ini` is inflated) or `nzbget.conf`. This module
//! recognises which one it is and reads what an import takes over from it: the Usenet servers
//! here, the categories in `RD-1590-04`. Only the formats were read, in each project's own
//! documentation and sources; no code was taken over.
//!
//! The file's text stays in one zeroed buffer, [`ForeignConfig`]; the readers borrow from it, and
//! a password leaves it only as a [`SecretString`].

mod categories;
pub mod configobj;
mod nzbget;
mod sabnzbd;

pub use categories::{
    DEFAULT_CATEGORY_KEY, ForeignCategory, HINT_FOLDER_UNRESOLVED, HINT_NO_JOB_FOLDER,
    HINT_PRIORITY_FORCED, HINT_PRIORITY_PAUSED, REFUSAL_NAME_MISSING,
};
use secrecy::{SecretString, zeroize::Zeroizing};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{
    ApiError,
    import_upload::{self, ImportFile, MAX_TEXT_BYTES},
};

/// The program a configuration file comes from.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ForeignFormat {
    /// `sabnzbd.ini`, or a backup archive holding it.
    Sabnzbd,
    /// `nzbget.conf`.
    Nzbget,
}

/// A configuration file of another program, recognised and held as zeroed text.
pub struct ForeignConfig {
    format: ForeignFormat,
    text: Zeroizing<String>,
}

impl std::fmt::Debug for ForeignConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ForeignConfig")
            .field("format", &self.format)
            .finish_non_exhaustive()
    }
}

/// Recognises the file: a ZIP is a SABnzbd backup, text is `sabnzbd.ini` or `nzbget.conf` by its
/// content. Anything else is refused under `import.format_unknown`.
pub fn read(file: &ImportFile) -> Result<ForeignConfig, ApiError> {
    if import_upload::is_zip(&file.bytes) {
        let ini = Zeroizing::new(import_upload::zip_entry(
            &file.bytes,
            &|name: &str| {
                name.rsplit('/')
                    .next()
                    .is_some_and(|base| base.eq_ignore_ascii_case("sabnzbd.ini"))
            },
            MAX_TEXT_BYTES as u64,
        )?);
        let text = import_upload::utf8_text(&ini)?;
        return Ok(ForeignConfig {
            format: ForeignFormat::Sabnzbd,
            text,
        });
    }
    let text = import_upload::utf8_text(&file.bytes)?;
    let format = recognise(&text).ok_or_else(|| {
        ApiError::bad_request(
            "import.format_unknown",
            "The file is neither a SABnzbd nor an NZBGet configuration",
        )
    })?;
    Ok(ForeignConfig { format, text })
}

impl ForeignConfig {
    /// Builds one from text directly; the tests and a caller that already holds the text use it.
    pub fn from_text(text: &str) -> Result<Self, ApiError> {
        let text = Zeroizing::new(text.to_owned());
        let format = recognise(&text).ok_or_else(|| {
            ApiError::bad_request(
                "import.format_unknown",
                "The file is neither a SABnzbd nor an NZBGet configuration",
            )
        })?;
        Ok(Self { format, text })
    }

    #[must_use]
    pub fn format(&self) -> ForeignFormat {
        self.format
    }

    /// The Usenet servers the file configures, in file order.
    #[must_use]
    pub fn servers(&self) -> Vec<ForeignServer> {
        match self.format {
            ForeignFormat::Sabnzbd => sabnzbd::servers(&self.text),
            ForeignFormat::Nzbget => nzbget::servers(&self.text),
        }
    }

    /// The categories the file configures, in file order; SABnzbd's `*` among them, marked
    /// `is_default` (RD-1590-04).
    #[must_use]
    pub fn categories(&self) -> Vec<ForeignCategory> {
        match self.format {
            ForeignFormat::Sabnzbd => categories::from_sabnzbd(&self.text),
            ForeignFormat::Nzbget => categories::from_nzbget(&self.text),
        }
    }
}

/// `nzbget.conf` names its options `Name=Value` with `ServerN.`/`CategoryN.` prefixes and a
/// `MainDir`; `sabnzbd.ini` has bracketed sections and a `__version__`.
fn recognise(text: &str) -> Option<ForeignFormat> {
    let mut sabnzbd = false;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let name = line.split_once('=').map(|(name, _)| name.trim());
        if let Some(name) = name
            && (nzbget::is_numbered_option(name) || name.eq_ignore_ascii_case("MainDir"))
        {
            return Some(ForeignFormat::Nzbget);
        }
        if matches!(
            line,
            "[servers]" | "[misc]" | "[categories]" | "[logging]" | "[ncenter]"
        ) || name == Some("__version__")
        {
            sabnzbd = true;
        }
    }
    sabnzbd.then_some(ForeignFormat::Sabnzbd)
}

/// One Usenet server as the other program configured it, mapped onto the fields here.
#[derive(Debug)]
pub struct ForeignServer {
    /// What names it in the file: the SABnzbd section name or `ServerN` in NZBGet. Stable for
    /// the same file, so a takeover names the servers the preview showed.
    pub key: String,
    /// The display name, else the section name (SABnzbd) or the host (NZBGet).
    pub name: String,
    /// Empty when the file names none: such a server is incomplete.
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub username: Option<String>,
    /// Decoded; never printed (`SecretString` redacts itself).
    pub password: Option<SecretString>,
    /// As the file says; `0` is "off" in both programs.
    pub connections: u32,
    /// The file's own rank: SABnzbd's `priority`, NZBGet's `Level`; lower goes first in both.
    pub rank: i64,
    pub enabled: bool,
    /// SABnzbd's `quota`, in bytes.
    pub quota_bytes: Option<u64>,
    /// Notes for the preview, as stable codes under `usenet_import.`.
    pub hints: Vec<&'static str>,
    /// The file's settings that have nothing to map onto here, by their names in the file.
    pub ignored: Vec<&'static str>,
    /// Why this server cannot be taken over, as a stable code; `None` when it can.
    pub refusal: Option<&'static str>,
}

/// The TLS certificate check was relaxed in the file; it stays on here.
pub const HINT_TLS_VERIFY_RELAXED: &str = "usenet_import.tls_verify_relaxed";
/// A cipher list was set; the service chooses its own.
pub const HINT_CIPHER_IGNORED: &str = "usenet_import.cipher_ignored";
/// The quota is taken over without a reset day; the file knows none.
pub const HINT_QUOTA_WITHOUT_RESET: &str = "usenet_import.quota_without_reset";
/// The quota could not be read and is left out.
pub const HINT_QUOTA_UNREADABLE: &str = "usenet_import.quota_unreadable";
/// The password could not be decoded.
pub const REFUSAL_PASSWORD_UNDECODABLE: &str = "usenet_import.password_undecodable";
/// The port is no number between 1 and 65535.
pub const REFUSAL_PORT_INVALID: &str = "usenet_import.port_invalid";

/// A port as the file writes it; empty is the program's default.
fn port_of(value: Option<&str>, default: u16) -> Result<u16, &'static str> {
    match value.map(str::trim).filter(|value| !value.is_empty()) {
        None => Ok(default),
        Some(value) => value
            .parse::<u16>()
            .ok()
            .filter(|port| *port > 0)
            .ok_or(REFUSAL_PORT_INVALID),
    }
}

/// A text value, `None` when empty.
fn text_of(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
#[path = "foreign_config_tests.rs"]
mod tests;
