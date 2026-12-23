//! Whether two paths lead to one place (RD-1640-10).
//!
//! A move that finds the file under the target name already takes it for the copy a stopped move
//! left and removes the original. Where the two names are one file, by a link, by a drive that is
//! mounted twice or by a name in other case, that was the only one. So two folders are compared
//! by where they lead ([`same_folder`]), and a file is not removed for a name that leads to it
//! ([`leads_to`]).
//!
//! A path that is not there leads nowhere and is the same as no other: nothing lies there that
//! could be lost. Every other error is handed on, and the caller leaves its files alone.

use std::{
    ffi::OsStr,
    fs,
    io::{Error, ErrorKind, Result},
    path::{Path, PathBuf},
};

/// How many links to a file are followed before they count as a circle; Linux stops at as many.
const LINKS_AT_MOST: usize = 40;

/// What of one folder shows in the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shared {
    Nothing,
    /// What lies in one is in the other, and not the other way round: a folder and a pool of
    /// several drives that shows it.
    Part,
    All,
}

/// Whether `one` and `other` are one folder, whichever way each leads there.
///
/// They are when they resolve to one path or, on Unix, have one device and file number. A share
/// or a drive that is mounted twice has neither, so otherwise an empty file is created in each and
/// looked for in the other. A stop in between leaves that file: its name begins like the staging
/// folder's, so no move takes it for somebody's file, but nothing removes it later, because no
/// clean-up knows the folder it is in. It is empty and stands in nobody's way.
///
/// # Errors
///
/// When a folder that is there cannot be read, or neither can be written to and nothing else says
/// that they are one.
pub async fn same_folder(one: &Path, other: &Path) -> Result<bool> {
    let (one, other) = (one.to_path_buf(), other.to_path_buf());
    blocking(move || Ok(shared(&one, &other)? == Shared::All)).await
}

/// Whether the name `path` is the file `file` itself or a link that leads to it, so that `path`
/// has nothing any more once `file` is removed. Another name of the same bytes, a hard link, does
/// not lead to it.
///
/// # Errors
///
/// As [`same_folder`].
pub async fn leads_to(path: &Path, file: &Path) -> Result<bool> {
    let (path, file) = (path.to_path_buf(), file.to_path_buf());
    blocking(move || leads_to_blocking(&path, &file)).await
}

/// Whether `path` is the very name `file`, by whichever way; a link to it is not.
pub(crate) async fn is_name_of(path: &Path, file: &Path) -> Result<bool> {
    let (path, file) = (path.to_path_buf(), file.to_path_buf());
    blocking(move || one_name(&path, &file)).await
}

/// [`leads_to`] for a caller that is in a blocking task already.
pub(crate) fn leads_to_blocking(path: &Path, file: &Path) -> Result<bool> {
    let mut name = path.to_path_buf();
    for _ in 0..LINKS_AT_MOST {
        if one_name(&name, file)? {
            return Ok(true);
        }
        match found(fs::symlink_metadata(&name))? {
            Some(there) if there.is_symlink() => {}
            _ => return Ok(false),
        }
        let next = fs::read_link(&name)?;
        name = match name.parent() {
            Some(folder) => folder.join(next),
            None => next,
        };
    }
    Err(Error::other(format!(
        "{} is a circle of links",
        path.display()
    )))
}

async fn blocking(ask: impl FnOnce() -> Result<bool> + Send + 'static) -> Result<bool> {
    tokio::task::spawn_blocking(ask)
        .await
        .map_err(Error::other)?
}

/// Whether the two paths are one entry of one folder. The last name of neither is followed.
fn one_name(one: &Path, other: &Path) -> Result<bool> {
    if one == other {
        return Ok(true);
    }
    let (Some(name), Some(other_name)) = (one.file_name(), other.file_name()) else {
        return Ok(false);
    };
    if name == other_name {
        return Ok(shared(folder_of(one), folder_of(other))? != Shared::Nothing);
    }
    // One name can have two spellings: other case, a short name, a composed letter. Resolved, a
    // link would be the file it leads to.
    for path in [one, other] {
        match found(fs::symlink_metadata(path))? {
            Some(there) if !there.is_symlink() => {}
            _ => return Ok(false),
        }
    }
    let (Some(first), Some(second)) = (resolved(one)?, resolved(other)?) else {
        return Ok(false);
    };
    if first == second {
        return Ok(true);
    }
    // A share on Linux that does not look at the case answers with the name it was asked for. Two
    // hard links whose names differ by case alone pass for one too: then both stay.
    Ok(differ_by_case_at_most(name, other_name)
        && same_numbers(&first, &second)?
        && shared(folder_of(one), folder_of(other))? != Shared::Nothing)
}

fn differ_by_case_at_most(one: &OsStr, other: &OsStr) -> bool {
    one.to_string_lossy().to_lowercase() == other.to_string_lossy().to_lowercase()
}

/// The folder `path` is in; the working folder for a bare name.
fn folder_of(path: &Path) -> &Path {
    match path.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => Path::new("."),
    }
}

fn shared(one: &Path, other: &Path) -> Result<Shared> {
    if one == other {
        return Ok(Shared::All);
    }
    let (Some(one), Some(other)) = (resolved(one)?, resolved(other)?) else {
        return Ok(Shared::Nothing);
    };
    if one == other || same_numbers(&one, &other)? {
        return Ok(Shared::All);
    }
    judge(shows_in(&one, &other), shows_in(&other, &one))
}

/// What the two probes say together. One that could not be made leaves the word to the other; a
/// folder nothing can be created in is one nothing can be removed from.
fn judge(there: Result<bool>, back: Result<bool>) -> Result<Shared> {
    match (there, back) {
        (Ok(true), Ok(true) | Err(_)) | (Err(_), Ok(true)) => Ok(Shared::All),
        (Ok(true), Ok(false)) | (Ok(false), Ok(true)) => Ok(Shared::Part),
        (Ok(false), _) | (_, Ok(false)) => Ok(Shared::Nothing),
        (Err(error), Err(_)) => Err(error),
    }
}

/// Whether a file created in `folder` is found in `other`.
fn shows_in(folder: &Path, other: &Path) -> Result<bool> {
    let name = format!(".rdownloader-same-folder-{}", uuid::Uuid::now_v7());
    let probe = folder.join(&name);
    fs::File::options()
        .write(true)
        .create_new(true)
        .open(&probe)?;
    let seen = found(fs::symlink_metadata(other.join(&name)));
    if let Err(error) = fs::remove_file(&probe) {
        tracing::warn!(path = %probe.display(), %error, "an empty probe file was left behind");
    }
    Ok(seen?.is_some())
}

/// `path` with its links resolved, in the case the system keeps; `None` when nothing is there.
fn resolved(path: &Path) -> Result<Option<PathBuf>> {
    found(dunce::canonicalize(path))
}

/// `None` for the answers that mean "nothing under that name".
fn found<T>(answer: Result<T>) -> Result<Option<T>> {
    match answer {
        Ok(there) => Ok(Some(there)),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
fn same_numbers(one: &Path, other: &Path) -> Result<bool> {
    use std::os::unix::fs::MetadataExt as _;
    let (one, other) = (fs::metadata(one)?, fs::metadata(other)?);
    Ok(one.dev() == other.dev() && one.ino() == other.ino())
}

/// The standard library has no such numbers here; the resolved path or the probe answers.
#[cfg(not(unix))]
fn same_numbers(_one: &Path, _other: &Path) -> Result<bool> {
    Ok(false)
}

#[cfg(test)]
#[path = "same_place_tests.rs"]
mod tests;
