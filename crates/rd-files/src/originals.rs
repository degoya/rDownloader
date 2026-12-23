//! What a copy was made of, so that afterwards only that is removed (RD-1640-06).
//!
//! A copy to another drive can take an hour, and somebody can work in the folder meanwhile. What
//! was added or changed since is in no copy, so it stays where it is, with the folders it is in.

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    time::SystemTime,
};

use crate::{
    same_place::leads_to_blocking,
    verified_move::{VerifiedMoveError, failed},
};

/// What a file looked like before it was read. A pipe has neither a size nor a time that stands
/// for its content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    size_bytes: u64,
    modified: Option<SystemTime>,
}

impl Stamp {
    pub(crate) fn of(metadata: &std::fs::Metadata) -> Self {
        Self {
            size_bytes: metadata.len(),
            modified: metadata
                .is_file()
                .then(|| metadata.modified().ok())
                .flatten(),
        }
    }
}

/// The files a proven copy holds, as they were when they were read, and the folders they are in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Originals {
    files: Vec<(PathBuf, Stamp)>,
    /// A folder comes before the ones in it.
    folders: Vec<PathBuf>,
    /// The name the copy is known by, where whoever made it knew that.
    copy: Option<PathBuf>,
}

impl Originals {
    pub(crate) fn file(path: &Path, stamp: Stamp) -> Self {
        let mut originals = Self::default();
        originals.add_file(path, stamp);
        originals
    }

    pub(crate) fn copied_to(mut self, copy: &Path) -> Self {
        self.copy = Some(copy.to_path_buf());
        self
    }

    pub(crate) fn add_file(&mut self, path: &Path, stamp: Stamp) {
        self.files.push((path.to_path_buf(), stamp));
    }

    pub(crate) fn add_folder(&mut self, path: &Path) {
        self.folders.push(path.to_path_buf());
    }

    pub(crate) fn has_files(&self) -> bool {
        !self.files.is_empty()
    }

    /// Removes the files that are still what was copied, and then the folders that are empty.
    /// One that stays does not keep the others; the first is the error. A file the name of the
    /// copy leads to is no copied original, and stays (RD-1640-10).
    pub(crate) fn remove(&self) -> Result<(), VerifiedMoveError> {
        let mut kept = None;
        for (path, stamp) in &self.files {
            if let Err(error) = self.remove_file(path, stamp) {
                kept.get_or_insert(error);
            }
        }
        for folder in self.folders.iter().rev() {
            match std::fs::remove_dir(folder) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) if error.kind() == ErrorKind::DirectoryNotEmpty => {
                    kept.get_or_insert(VerifiedMoveError::Changed(folder.clone()));
                }
                Err(error) => {
                    kept.get_or_insert(failed(folder, folder, error));
                }
            }
        }
        kept.map_or(Ok(()), Err)
    }

    fn remove_file(&self, path: &Path, stamp: &Stamp) -> Result<(), VerifiedMoveError> {
        if let Some(copy) = &self.copy
            && leads_to_blocking(copy, path).map_err(|error| failed(path, copy, error))?
        {
            return Ok(());
        }
        remove_unchanged(path, stamp)
    }
}

fn remove_unchanged(path: &Path, stamp: &Stamp) -> Result<(), VerifiedMoveError> {
    let gone = |error: &std::io::Error| error.kind() == ErrorKind::NotFound;
    match std::fs::metadata(path) {
        Ok(now) if Stamp::of(&now) == *stamp => match std::fs::remove_file(path) {
            Err(error) if !gone(&error) => Err(failed(path, path, error)),
            _ => Ok(()),
        },
        Ok(_) => Err(VerifiedMoveError::Changed(path.to_path_buf())),
        // Nothing there, or a link whose file went.
        Err(error) if gone(&error) => match std::fs::symlink_metadata(path) {
            Err(error) if gone(&error) => Ok(()),
            _ => Err(VerifiedMoveError::Changed(path.to_path_buf())),
        },
        Err(error) => Err(failed(path, path, error)),
    }
}
