//! What a copy was made of, so that afterwards only that is removed (RD-1640-06).
//!
//! A copy to another drive can take an hour, and somebody can work in the folder meanwhile. What
//! was added or changed since is in no copy, so it stays where it is, with the folders it is in.

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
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

/// One file as it was at a moment, to be removed later only if it still is (RD-1650-06).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeenFile {
    path: PathBuf,
    stamp: Stamp,
}

impl SeenFile {
    /// `path` as it is now.
    ///
    /// # Errors
    ///
    /// When it is not there or cannot be read.
    pub fn now(path: &Path) -> std::io::Result<Self> {
        Ok(Self {
            path: path.to_path_buf(),
            stamp: Stamp::of(&std::fs::metadata(path)?),
        })
    }

    /// The file as a record keeps it for a later start: where it lay, its size and its time in
    /// nanoseconds from 1970. A time no record can hold is left out, and the file then stays.
    #[must_use]
    pub fn to_record(&self) -> (&Path, u64, Option<i64>) {
        let nanos = |time: SystemTime| match time.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(after) => i64::try_from(after.as_nanos()).ok(),
            Err(before) => i64::try_from(before.duration().as_nanos())
                .ok()
                .map(|nanos| -nanos),
        };
        let Stamp {
            size_bytes,
            modified,
        } = self.stamp;
        (&self.path, size_bytes, modified.and_then(nanos))
    }

    /// The file at `path` as [`Self::to_record`] gave it.
    #[must_use]
    pub fn from_record(path: PathBuf, size_bytes: u64, nanos: Option<i64>) -> Self {
        let time = |nanos: i64| {
            let distance = Duration::from_nanos(nanos.unsigned_abs());
            if nanos < 0 {
                SystemTime::UNIX_EPOCH.checked_sub(distance)
            } else {
                SystemTime::UNIX_EPOCH.checked_add(distance)
            }
        };
        Self {
            path,
            stamp: Stamp {
                size_bytes,
                modified: nanos.and_then(time),
            },
        }
    }

    /// Removes the file if it still is what was seen; one that is gone already is no error.
    ///
    /// # Errors
    ///
    /// [`VerifiedMoveError::Changed`] when something else lies there now, which stays; otherwise
    /// what the file system said.
    pub fn remove(&self) -> Result<(), VerifiedMoveError> {
        remove_unchanged(&self.path, &self.stamp)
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

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::SeenFile;
    use crate::VerifiedMoveError;

    #[test]
    fn a_seen_file_is_removed_only_while_it_is_the_one_that_was_seen() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("a.zip");
        std::fs::write(&path, b"archive").expect("file");
        let seen = SeenFile::now(&path).expect("seen");

        std::fs::write(&path, b"something else").expect("file");
        assert!(
            matches!(seen.remove(), Err(VerifiedMoveError::Changed(changed)) if changed == path)
        );
        assert!(path.is_file());

        let seen = SeenFile::now(&path).expect("seen");
        seen.remove().expect("remove");
        assert!(!path.exists());
        seen.remove().expect("gone already");
        assert!(SeenFile::now(&path).is_err());
    }

    #[test]
    fn a_seen_file_comes_back_from_its_record() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("a.zip");
        std::fs::write(&path, b"archive").expect("file");
        for seconds in [-5, 0, 1_700_000_000] {
            let time = SystemTime::UNIX_EPOCH;
            let distance = Duration::new(i64::unsigned_abs(seconds), 123_456_700);
            let time = if seconds < 0 {
                time - distance
            } else {
                time + distance
            };
            let file = std::fs::File::options().write(true).open(&path);
            file.expect("open").set_modified(time).expect("time");
            let seen = SeenFile::now(&path).expect("seen");
            let (at, size_bytes, nanos) = seen.to_record();
            assert_eq!(
                SeenFile::from_record(at.to_path_buf(), size_bytes, nanos),
                seen
            );
        }
    }
}
