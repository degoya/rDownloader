//! Whether two paths lead to one place (RD-1640-10).
//!
//! A move that finds the file under the target name already takes it for the copy a stopped move
//! left and removes the original. Where the two names are one file, by a link, by a drive that is
//! mounted twice or by a name in other case, that was the only one. So two folders are compared
//! by where they lead ([`same_folder`]), and a file is not removed for a name that leads to it
//! ([`leads_to`]).
//!
//! Whoever deletes in a folder asks [`folders_overlap`] about every other folder that must not lose
//! anything (RD-1650-05).
//!
//! Whoever moves or copies a folder asks [`holds_folder`] whether it goes into itself (RD-1660-02).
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

/// Whether what lies in one of the two folders can lie in the other as well: they are one folder
/// ([`same_folder`]), one is somewhere inside the other, or one is a pool that shows the other.
///
/// Asked for many folders at once, so an empty file is created only where nothing else can tell: on
/// another drive, which may be this one mounted a second time, or for names that are alike. A folder
/// inside a drive that is mounted twice is recognised by the name of the outer folder.
///
/// # Errors
///
/// As [`same_folder`].
pub async fn folders_overlap(one: &Path, other: &Path) -> Result<bool> {
    let (one, other) = (one.to_path_buf(), other.to_path_buf());
    blocking(move || overlap(&one, &other)).await
}

/// Whether the folder `inner` is `outer` or lies somewhere in it, whichever way each leads there; a
/// link counts for the folder behind it. `false` when `outer` is no folder.
///
/// On one drive the paths and the numbers of the folders around `inner` tell. On another one, which
/// may be the same mounted a second time, an empty file is created in `inner` and looked for in
/// `outer`, but only where `outer` has a folder it could be, and in `outer` only where the names of
/// the two are alike.
///
/// # Errors
///
/// As [`same_folder`].
pub async fn holds_folder(outer: &Path, inner: &Path) -> Result<bool> {
    let (outer, inner) = (outer.to_path_buf(), inner.to_path_buf());
    blocking(move || holds(&outer, &inner)).await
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

/// Whether the two paths are one entry of one folder: another way to the folder, or the same name
/// in other case where the file system does not look at the case. A link is not the file it leads
/// to. For a caller that is in a blocking task already.
///
/// # Errors
///
/// As [`same_folder`].
pub fn same_entry(one: &Path, other: &Path) -> Result<bool> {
    one_name(one, other)
}

/// [`same_entry`] for many entries that only have a name in common. Their folders are asked as
/// [`folders_overlap`] asks, so no empty file is created where the paths tell already.
pub(crate) fn one_entry(one: &Path, other: &Path) -> Result<bool> {
    if one == other {
        return Ok(true);
    }
    Ok(overlap(folder_of(one), folder_of(other))? && one_name(one, other)?)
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

/// Whether what lies in one of the two folders shows in the other, one inside the other not
/// counted.
pub(crate) fn share_a_place(one: &Path, other: &Path) -> Result<bool> {
    Ok(shared(one, other)? != Shared::Nothing)
}

/// Whether two names stand for one entry of one folder, wherever each leads. Unlike [`same_entry`] it
/// says so of a name with nothing under it too, and asks a drive that may be mounted twice only
/// where the folders have one name as well. Two names that differ by case count as one.
pub(crate) fn same_spot(one: &Path, other: &Path) -> Result<bool> {
    if !alike(one, other) {
        return Ok(false);
    }
    let (Some(one), Some(other)) = (resolved(folder_of(one))?, resolved(folder_of(other))?) else {
        return Ok(false);
    };
    if one == other || same_numbers(&one, &other)? {
        return Ok(true);
    }
    Ok(!one_drive(&one, &other)? && alike(&one, &other) && share_a_place(&one, &other)?)
}

/// The folder `path` is in; the working folder for a bare name.
pub(crate) fn folder_of(path: &Path) -> &Path {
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

fn overlap(one: &Path, other: &Path) -> Result<bool> {
    let (Some(one), Some(other)) = (resolved(one)?, resolved(other)?) else {
        return Ok(false);
    };
    if one.starts_with(&other) || other.starts_with(&one) || same_numbers(&one, &other)? {
        return Ok(true);
    }
    let elsewhere = !one_drive(&one, &other)?;
    if (elsewhere || alike(&one, &other)) && shared(&one, &other)? != Shared::Nothing {
        return Ok(true);
    }
    for (outer, inner) in [(&one, &other), (&other, &one)] {
        for around in inner.ancestors().skip(1) {
            if same_numbers(outer, around)?
                || (elsewhere && alike(outer, around) && shared(outer, around)? != Shared::Nothing)
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// [`holds_folder`] for a caller that is in a blocking task already.
pub(crate) fn holds(outer: &Path, inner: &Path) -> Result<bool> {
    // Asked first: a link that is a circle cannot be resolved, and holds nothing.
    if !fs::metadata(outer).is_ok_and(|there| there.is_dir()) {
        return Ok(false);
    }
    let (Some(outer), Some(inner)) = (resolved(outer)?, resolved(inner)?) else {
        return Ok(false);
    };
    if inner.starts_with(&outer) {
        return Ok(true);
    }
    for around in inner.ancestors() {
        if same_numbers(&outer, around)? {
            return Ok(true);
        }
    }
    if one_drive(&outer, &inner)? {
        return Ok(false);
    }
    holds_by_another_mount(&outer, &inner)
}

/// Whether `inner` shows in `outer` at the place it would have if one of the folders around it, or
/// it itself, were `outer` by a second mount.
fn holds_by_another_mount(outer: &Path, inner: &Path) -> Result<bool> {
    for around in inner.ancestors() {
        let Ok(below) = inner.strip_prefix(around) else {
            continue;
        };
        // Joined to nothing a path would end in a separator.
        let there = if below.as_os_str().is_empty() {
            outer.to_path_buf()
        } else {
            outer.join(below)
        };
        if !found(fs::metadata(&there))?.is_some_and(|there| there.is_dir()) {
            continue;
        }
        let back = if alike(&there, inner) {
            shows_in(&there, inner)
        } else {
            Ok(false)
        };
        if judge(shows_in(inner, &there), back)? != Shared::Nothing {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the last names of two folders are one name, whatever its case.
fn alike(one: &Path, other: &Path) -> bool {
    match (one.file_name(), other.file_name()) {
        (Some(one), Some(other)) => differ_by_case_at_most(one, other),
        _ => false,
    }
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
pub(crate) fn same_numbers(one: &Path, other: &Path) -> Result<bool> {
    use std::os::unix::fs::MetadataExt as _;
    let (one, other) = (fs::metadata(one)?, fs::metadata(other)?);
    Ok(one.dev() == other.dev() && one.ino() == other.ino())
}

/// Whether two resolved paths are on one mounted drive, where their numbers tell them apart.
#[cfg(unix)]
fn one_drive(one: &Path, other: &Path) -> Result<bool> {
    use std::os::unix::fs::MetadataExt as _;
    Ok(fs::metadata(one)?.dev() == fs::metadata(other)?.dev())
}

/// A resolved path begins with its drive or share, and there a folder has one path.
#[cfg(not(unix))]
fn one_drive(one: &Path, other: &Path) -> Result<bool> {
    Ok(one.components().next() == other.components().next())
}

/// The standard library has no such numbers here; the resolved path or the probe answers.
#[cfg(not(unix))]
pub(crate) fn same_numbers(_one: &Path, _other: &Path) -> Result<bool> {
    Ok(false)
}

#[cfg(test)]
#[path = "same_place_tests.rs"]
mod tests;
