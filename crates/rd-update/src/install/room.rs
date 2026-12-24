//! Whether an update has the space it writes (RD-1650-26).
//!
//! An update writes to two folders, which may lie on one file system or on two: the unpacked new
//! version beside the previous one in the program folder, and in the data folder the download,
//! the copy of the database before the update, the copy the new version takes before it changes
//! the schema, and the one the way back puts in place while the database it replaces is still
//! kept. The service asks for all of it before the first of these is written ([`before_update`]);
//! the updater asks again for what is still to come once the service has stopped
//! ([`before_switch`]), when nothing is replaced yet.
//!
//! What lands on one file system is counted together, with a margin. One that does not say how
//! much is free refuses nothing: the update goes on, and the log says so.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use super::{DOWNLOAD_DIR, InstallError, Plan, update_dir};

/// The refusal before anything is written; it carries a [`Shortage`].
pub const NOT_ENOUGH_SPACE: &str = "update.not_enough_space";
/// The refusal of a check behind the first one, whose code alone reaches the interface.
pub const SPACE_RAN_OUT: &str = "update.space_ran_out";

/// The least kept free beside an update's files: the journal, the logs and what the service
/// writes meanwhile.
const LEAST_MARGIN: u64 = 64 << 20;
/// The share of the files kept free, one in this many.
const MARGIN_SHARE: u64 = 10;

/// The bytes an update writes to `folder`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Need {
    pub folder: PathBuf,
    pub bytes: u64,
}

/// A file system with less free than the update needs there, the margin included.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Shortage {
    /// One of the update's folders on it.
    pub folder: PathBuf,
    pub needed: u64,
    pub available: u64,
}

/// What the service knows before an update.
#[derive(Clone, Copy, Debug)]
pub struct Update<'a> {
    pub install_dir: &'a Path,
    pub data_dir: &'a Path,
    pub database: &'a Path,
    /// The size of the file to install.
    pub artifact_size: u64,
    /// Whether the new version may change the schema and so copies the database once more.
    pub schema_change: bool,
}

/// Refuses an update without a writable program folder or without the space for everything it
/// writes, the way back included.
///
/// # Errors
///
/// `update.install_dir_not_writable` or [`NOT_ENOUGH_SPACE`].
pub fn before_update(update: &Update<'_>) -> Result<(), InstallError> {
    writable(update.install_dir)?;
    enough(NOT_ENOUGH_SPACE, &needs(update))
}

/// Refuses the switch when the space for what is still to be written is gone: the new program,
/// and the database copy the way back puts in place.
///
/// # Errors
///
/// `update.install_dir_not_writable` or [`SPACE_RAN_OUT`].
pub fn before_switch(plan: &Plan) -> Result<(), InstallError> {
    writable(&plan.install_dir)?;
    let copy = plan.database_copy.as_deref().map_or(0, size);
    enough(
        SPACE_RAN_OUT,
        &[
            program(&plan.install_dir, plan.size),
            Need {
                folder: plan.data_dir.clone(),
                bytes: copy,
            },
        ],
    )
}

/// Refuses an install that cannot succeed: a program folder this process may not write, or a
/// volume without the space for the unpacked copy beside the previous one. All an update without
/// a database needs, the capture agent's.
///
/// # Errors
///
/// `update.install_dir_not_writable` or [`SPACE_RAN_OUT`].
pub fn preflight(install_dir: &Path, artifact_size: u64) -> Result<(), InstallError> {
    writable(install_dir)?;
    enough(SPACE_RAN_OUT, &[program(install_dir, artifact_size)])
}

fn writable(install_dir: &Path) -> Result<(), InstallError> {
    let probe = install_dir.join(".update-probe");
    let written = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&probe)
        .and_then(|mut file| file.write_all(b"probe"));
    let _ = fs::remove_file(&probe);
    written.map_err(|error| {
        InstallError::new(
            "update.install_dir_not_writable",
            format!("{} cannot be written: {error}", install_dir.display()),
        )
    })
}

/// The new program: twice its packed size, which it is unpacked to.
fn program(install_dir: &Path, artifact_size: u64) -> Need {
    Need {
        folder: install_dir.to_path_buf(),
        bytes: artifact_size.saturating_mul(2),
    }
}

fn needs(update: &Update<'_>) -> [Need; 2] {
    let mut journal = update.database.as_os_str().to_owned();
    journal.push("-wal");
    let database = size(update.database).saturating_add(size(Path::new(&journal)));
    let copies = if update.schema_change { 3 } else { 2 };
    let download = if downloaded(update.data_dir, update.artifact_size) {
        0
    } else {
        update.artifact_size
    };
    [
        program(update.install_dir, update.artifact_size),
        Need {
            folder: update.data_dir.to_path_buf(),
            bytes: database.saturating_mul(copies).saturating_add(download),
        },
    ]
}

/// The size of the file at `path`; a missing one has none.
fn size(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |metadata| metadata.len())
}

/// Whether a background download already took its space. Whether it is the right file is checked
/// before it is used.
fn downloaded(data: &Path, artifact_size: u64) -> bool {
    fs::read_dir(update_dir(data).join(DOWNLOAD_DIR)).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|entry| size(&entry.path()) == artifact_size)
    })
}

fn enough(code: &'static str, needs: &[Need]) -> Result<(), InstallError> {
    let Some(shortage) = shortage(needs, file_system, |folder| fs4::available_space(folder)) else {
        return Ok(());
    };
    Err(InstallError {
        code,
        detail: format!(
            "{} has {} bytes free, the update needs {}",
            shortage.folder.display(),
            shortage.available,
            shortage.needed
        ),
        shortage: Some(shortage),
    })
}

/// The first file system without the room for what `needs` puts on it, margin included.
/// `file_system` names the one a folder is on; folders it cannot tell apart count together.
fn shortage<Id: PartialEq>(
    needs: &[Need],
    file_system: impl Fn(&Path) -> Id,
    available: impl Fn(&Path) -> io::Result<u64>,
) -> Option<Shortage> {
    let mut volumes: Vec<(Id, Need)> = Vec::new();
    for need in needs {
        let id = file_system(&need.folder);
        match volumes.iter_mut().find(|(known, _)| *known == id) {
            // The folder that takes the most is the one to name.
            Some((_, volume)) => {
                if need.bytes > volume.bytes {
                    volume.folder.clone_from(&need.folder);
                }
                volume.bytes = volume.bytes.saturating_add(need.bytes);
            }
            None => volumes.push((id, need.clone())),
        }
    }
    volumes.into_iter().find_map(|(_, Need { folder, bytes })| {
        let needed = bytes.saturating_add((bytes / MARGIN_SHARE).max(LEAST_MARGIN));
        match available(&folder) {
            Ok(free) if free < needed => Some(Shortage {
                folder,
                needed,
                available: free,
            }),
            Ok(_) => None,
            Err(error) => {
                tracing::warn!(%error, folder = %folder.display(), needed, "the free space is unknown; the update goes on without the check");
                None
            }
        }
    })
}

/// The device a folder is on.
#[cfg(unix)]
fn file_system(folder: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt as _;
    fs::metadata(folder).ok().map(|metadata| metadata.dev())
}

/// The drive or share a folder is on, its links followed.
#[cfg(not(unix))]
fn file_system(folder: &Path) -> Option<std::ffi::OsString> {
    let folder = fs::canonicalize(folder).ok()?;
    match folder.components().next()? {
        std::path::Component::Prefix(prefix) => Some(prefix.as_os_str().to_ascii_uppercase()),
        _ => None,
    }
}

#[cfg(test)]
#[path = "room_tests.rs"]
mod tests;
