//! What an archive says about itself (RD-160-01).
//!
//! Format version 2 (RD-1650-19) added the user's own scripts, the archive password list and what a
//! backup had to leave out. Version 1 has none of them and is read as before.
//!
//! The manifest is the first member of the archive's tar stream and names every other member
//! with its size and SHA-256. A restore (RD-160-03) and the integrity check of RD-160-02 read it
//! before anything else, and a member it does not name is refused rather than unpacked.

use rd_core::Timestamp;
use serde::{Deserialize, Serialize};

/// The format name every manifest carries.
pub(crate) const FORMAT: &str = "rdownloader-backup";
/// The format version this build writes; it reads this one and every earlier one.
pub const FORMAT_VERSION: u32 = 2;
/// The manifest's own member name; always the first member.
pub(crate) const MANIFEST_NAME: &str = "manifest.json";
/// The largest manifest a reader accepts.
pub const MAX_MANIFEST_BYTES: u64 = 16 << 20;

/// Member names of the fixed parts.
pub const SETTINGS_PART: &str = "settings.json";
pub const DATABASE_PART: &str = "database.sqlite3";
pub const PLUGIN_TRUST_PART: &str = "plugin-trust.json";
pub const PARTIAL_TRANSFERS_PART: &str = "partial-transfers.json";
/// Folder prefixes of the parts copied file by file.
pub(crate) const TORRENT_SESSION_PREFIX: &str = "torrent-session";
pub const TORRENT_FILES_PREFIX: &str = "torrents";
/// The user's own scripts, by their paths below the scripts folder.
pub const SCRIPTS_PREFIX: &str = "scripts";
/// The archive password list.
pub const PASSWORD_LIST_PART: &str = "passwords.txt";

/// The most scripts a backup holds, and the most bytes they have together. Far above a folder of
/// scripts and far below a program environment somebody unpacked into it.
pub const MAX_SCRIPTS: usize = 2_000;
pub const MAX_SCRIPT_BYTES: u64 = 256 << 20;
/// The largest password list a backup holds.
pub const MAX_PASSWORD_LIST_BYTES: u64 = 16 << 20;

/// Stable codes of [`LeftOut`]: some files of the scripts folder, all of it, the password list.
pub const SCRIPTS_LEFT_OUT: &str = "backup.scripts_left_out";
pub const SCRIPTS_FOLDER_LEFT_OUT: &str = "backup.scripts_folder_left_out";
pub const PASSWORD_LIST_LEFT_OUT: &str = "backup.password_list_left_out";

/// What a part is.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PartKind {
    /// The settings bundle, its credentials sealed under the backup key.
    Settings,
    /// The consistent copy of the database: queue, LinkGrabber, post-processing, history.
    Database,
    /// The plugin trust tables, read from the copy.
    PluginTrust,
    /// Every unfinished download with its checkpoints, read from the copy.
    PartialTransfers,
    /// One file of the torrent engine's persisted session.
    TorrentSession,
    /// One stored `.torrent` file a queue row points at.
    TorrentFile,
    /// One file of the user's scripts folder, its executable bit in the member's mode.
    Script,
    /// The archive password list.
    PasswordList,
    /// A kind only a newer version knows; what lets this one read such a manifest and name the
    /// version instead of calling the archive damaged.
    #[serde(other)]
    Unknown,
}

/// One member of the archive.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ManifestPart {
    /// The member name, `/`-separated.
    pub name: String,
    pub kind: PartKind,
    pub size: u64,
    /// Lowercase hex.
    pub sha256: String,
}

/// Something the backup could not hold, for the run's row and the preview of a restore.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct LeftOut {
    /// A stable code, translated like an error code.
    pub code: String,
    pub count: u64,
}

/// Why a manifest is refused although its archive is whole.
#[derive(Clone, Copy, Debug, thiserror::Error, PartialEq, Eq)]
pub(crate) enum ManifestRefusal {
    #[error("backup format version {0} is newer than this version reads")]
    Newer(u32),
    #[error("the archive holds {files} scripts with {bytes} bytes, more than a backup ever does")]
    TooManyScripts { files: usize, bytes: u64 },
}

impl ManifestRefusal {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Newer(_) => "backup.restore_format_newer",
            Self::TooManyScripts { .. } => "backup.restore_scripts_too_large",
        }
    }
}

/// The first member of every archive.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Manifest {
    pub format: String,
    pub format_version: u32,
    pub created_at: Timestamp,
    /// The version of rDownloader that wrote the archive.
    pub app_version: String,
    pub parts: Vec<ManifestPart>,
    /// What the backup had to leave out; empty in format version 1.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<LeftOut>,
}

impl Manifest {
    /// A manifest of this format version.
    #[must_use]
    pub fn new(created_at: Timestamp, app_version: String, parts: Vec<ManifestPart>) -> Self {
        Self {
            format: FORMAT.to_owned(),
            format_version: FORMAT_VERSION,
            created_at,
            app_version,
            parts,
            left_out: Vec::new(),
        }
    }

    /// Whether this build can read what the manifest describes, checked before a member is: the
    /// format, that a script and the password list are called what a restore puts in place and
    /// nothing else is, and that the scripts stay within what a backup writes.
    ///
    /// # Errors
    ///
    /// A [`ManifestRefusal`] for a newer format and too many scripts; anything else is damage.
    pub(crate) fn check(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.format == FORMAT && self.format_version > 0,
            "unsupported backup format {} version {}",
            self.format,
            self.format_version
        );
        if self.format_version > FORMAT_VERSION {
            return Err(ManifestRefusal::Newer(self.format_version).into());
        }
        let (mut files, mut bytes) = (0_usize, 0_u64);
        for part in &self.parts {
            // Compared without case, and nothing but ASCII beside a script: a file system that
            // folds names would otherwise put another part among the scripts, uncounted.
            let first = part.name.split('/').next().unwrap_or_default();
            let elsewhere = first.is_ascii()
                && !first.eq_ignore_ascii_case(SCRIPTS_PREFIX)
                && !first.eq_ignore_ascii_case(PASSWORD_LIST_PART);
            let named_so = match part.kind {
                PartKind::Script => part
                    .name
                    .strip_prefix(SCRIPTS_PREFIX)
                    .and_then(|rest| rest.strip_prefix('/'))
                    .is_some_and(|below| !below.is_empty()),
                PartKind::PasswordList => {
                    part.name == PASSWORD_LIST_PART && part.size <= MAX_PASSWORD_LIST_BYTES
                }
                PartKind::Unknown => false,
                _ => elsewhere,
            };
            anyhow::ensure!(
                named_so,
                "archive member {} is not what the manifest says it is",
                part.name
            );
            if part.kind == PartKind::Script {
                files += 1;
                bytes = bytes.saturating_add(part.size);
            }
        }
        if files > MAX_SCRIPTS || bytes > MAX_SCRIPT_BYTES {
            return Err(ManifestRefusal::TooManyScripts { files, bytes }.into());
        }
        Ok(())
    }

    /// How many of the user's scripts the archive holds.
    #[must_use]
    pub fn scripts(&self) -> usize {
        self.parts
            .iter()
            .filter(|part| part.kind == PartKind::Script)
            .count()
    }

    /// The part of a member name, if the manifest names it.
    #[must_use]
    pub fn part(&self, name: &str) -> Option<&ManifestPart> {
        self.parts.iter().find(|part| part.name == name)
    }
}

/// Whether `name` is a member name an archive may carry: relative, `/`-separated, no empty,
/// `.` or `..` segment, no backslash or drive colon. Checked on writing and on reading, so a
/// crafted archive cannot place a file outside the folder it is opened into.
///
/// Nor a segment Windows reads as another one (RD-1190-22): a device name such as `CON` or
/// `nul.torrent`, which opens the device instead of a file, or a trailing dot or space, which
/// Windows drops, so two members would land on one file.
#[must_use]
pub(crate) fn is_safe_member_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 1_024
        && !name.contains(['\\', ':', '\0'])
        && name.split('/').all(|segment| {
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && !segment.ends_with(['.', ' '])
                && !rd_files::is_windows_reserved(segment)
        })
}

#[cfg(test)]
mod tests {
    use super::is_safe_member_name;

    #[test]
    fn only_plain_relative_member_names_are_accepted() {
        for good in [
            "manifest.json",
            "torrent-session/session.json",
            "torrents/a b.torrent",
        ] {
            assert!(is_safe_member_name(good), "{good}");
        }
        for bad in [
            "",
            "/etc/passwd",
            "../outside",
            "torrents/../../outside",
            "torrents//double",
            "./here",
            "C:/Windows",
            "torrents\\evil",
            "trailing/",
            "torrents/CON",
            "torrents/nul.torrent",
            "torrents/COM1.fastresume",
            "torrents/dotted.",
            "torrents/spaced ",
            "dotted./inside",
        ] {
            assert!(!is_safe_member_name(bad), "{bad}");
        }
    }
}
