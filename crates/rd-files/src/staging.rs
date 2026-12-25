//! The folder inside a package folder that holds the files of transfers still running.
//!
//! The files of a package share it, and whichever ends removes it when it is empty. Another one may
//! be between creating the folder and opening its file in it (RD-1670-03), so the first file of a
//! transfer is opened with [`open_in_staging`], which creates the folder once more. Once the file is
//! there, the folder is not empty.
//!
//! Only in the folder it was in before: an unmounted drive leaves its mount point behind, an empty
//! folder on the disk below, and nothing may be created there (RD-1630-04).

use std::{
    collections::HashMap,
    io::{Error, ErrorKind, Result},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

/// How often the folder is created again before the error counts.
const ATTEMPTS: u32 = 10;

/// How long Windows gets to let go of a folder that is being removed.
const RELEASE_WAIT: Duration = Duration::from_millis(25);

/// How many staging folders are remembered. One that is not only loses the second try.
const REMEMBERED: usize = 4096;

/// Device and file number of a folder. Windows has neither without `unsafe`, and needs none: a
/// drive that is gone takes its folders with it.
type Identity = (u64, u64);

/// The folders the staging folders were created in.
static CREATED_IN: Mutex<Option<HashMap<PathBuf, Identity>>> = Mutex::new(None);

fn created_in() -> MutexGuard<'static, Option<HashMap<PathBuf, Identity>>> {
    CREATED_IN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Creates the staging folder at `staging`, and remembers the folder it is in for
/// [`open_in_staging`].
///
/// # Errors
///
/// When the folder cannot be created.
pub async fn create_staging(staging: &Path) -> Result<()> {
    let staging = staging.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut created = std::fs::create_dir_all(&staging);
        for _ in 1..ATTEMPTS {
            match &created {
                // It was there, and was removed before anybody could look at it.
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) if is_being_removed(error) => std::thread::sleep(RELEASE_WAIT),
                _ => break,
            }
            created = std::fs::create_dir_all(&staging);
        }
        created?;
        if let Some(folder) = staging.parent().and_then(identity) {
            let mut known = created_in();
            let known = known.get_or_insert_default();
            if known.len() >= REMEMBERED {
                known.clear();
            }
            known.insert(staging, folder);
        }
        Ok(())
    })
    .await
    .map_err(Error::other)?
}

/// `open`, which creates or renames a file to `path`, once more when the staging folder `path` lies
/// in was removed since [`create_staging`]. Blocking.
///
/// # Errors
///
/// The one of `open`; also when the folder the staging folder was in is another one by now.
pub fn open_in_staging<T>(path: &Path, open: impl Fn() -> Result<T>) -> Result<T> {
    let mut opened = open();
    for _ in 1..ATTEMPTS {
        match &opened {
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) if is_being_removed(error) => std::thread::sleep(RELEASE_WAIT),
            _ => break,
        }
        if !path.parent().is_some_and(create_again) {
            break;
        }
        opened = open();
    }
    opened
}

/// Creates the staging folder again, and nothing above it; `false` when it must not or cannot be.
fn create_again(staging: &Path) -> bool {
    let before = created_in()
        .as_ref()
        .and_then(|known| known.get(staging).copied());
    if before.is_none() || staging.parent().and_then(identity) != before {
        return false;
    }
    match std::fs::create_dir(staging) {
        Ok(()) => true,
        Err(error) => error.kind() == ErrorKind::AlreadyExists || is_being_removed(&error),
    }
}

/// Windows denies access to a folder that is removed while somebody still looks at it.
fn is_being_removed(error: &Error) -> bool {
    cfg!(windows) && error.kind() == ErrorKind::PermissionDenied
}

#[cfg(unix)]
fn identity(folder: &Path) -> Option<Identity> {
    use std::os::unix::fs::MetadataExt as _;
    let folder = std::fs::metadata(folder).ok()?;
    Some((folder.dev(), folder.ino()))
}

#[cfg(not(unix))]
fn identity(folder: &Path) -> Option<Identity> {
    folder.is_dir().then_some((0, 0))
}
