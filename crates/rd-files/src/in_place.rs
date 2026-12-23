//! Whether what lies under a name is still what was written there (RD-1630-04).
//!
//! A drive that is unmounted while a file on it is open, or mounted over the folder a file is
//! being written into, leaves the writer with a file nobody finds under its name any more. What
//! the name leads to afterwards can be an older, half-loaded one, and a rename takes that.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

/// Fails unless `path` leads to the file `open` describes.
///
/// Told by device and file number; on a file system that makes the numbers up (some network and
/// FUSE mounts) two of them for one file are settled by its length and time. Windows has no such
/// pair without `unsafe`, and does not need it: a volume that is taken away takes the open handle
/// with it, so every write and the final sync fail there. The name has to lead to a file all the
/// same.
pub async fn ensure_in_place(path: &Path, open: &std::fs::Metadata) -> Result<()> {
    let there = tokio::fs::metadata(path).await;
    if there.is_ok_and(|there| same_file(&there, open)) {
        return Ok(());
    }
    bail!(
        "{} is no longer the file that was written; was the drive it is on changed?",
        path.display()
    );
}

#[cfg(unix)]
fn same_file(one: &std::fs::Metadata, other: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let times = |file: &std::fs::Metadata| (file.mtime(), file.mtime_nsec());
    one.dev() == other.dev()
        && (one.ino() == other.ino() || (one.len() == other.len() && times(one) == times(other)))
}

#[cfg(not(unix))]
fn same_file(one: &std::fs::Metadata, other: &std::fs::Metadata) -> bool {
    one.is_file() && other.is_file()
}

/// `folder` with its links resolved, or as it is given while it is not there: two ways to one
/// folder compare as equal.
pub async fn resolved_folder(folder: &Path) -> PathBuf {
    let given = folder.to_path_buf();
    tokio::task::spawn_blocking(move || dunce::canonicalize(given))
        .await
        .ok()
        .and_then(std::io::Result::ok)
        .unwrap_or_else(|| folder.to_path_buf())
}

/// A folder and the mount point it lies below.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mounted {
    /// The folder with its links resolved, whether it is there or not.
    pub path: PathBuf,
    /// The topmost folder of the file system a write to `path` lands on.
    pub mount_point: PathBuf,
}

/// Where a write to `path` lands now; `None` where that cannot be told.
///
/// Unix only. On Windows a drive that is gone takes its letter with it, and creating the folder
/// fails instead of leading to another disk.
#[must_use]
pub fn mounted(path: &Path) -> Option<Mounted> {
    mounted_by(path, device)
}

#[cfg(unix)]
fn device(path: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(path).ok().map(|metadata| metadata.dev())
}

#[cfg(not(unix))]
fn device(_path: &Path) -> Option<u64> {
    None
}

/// [`mounted`] with the device of a folder answered by `device`.
fn mounted_by(path: &Path, device: impl Fn(&Path) -> Option<u64>) -> Option<Mounted> {
    if !path.is_absolute() {
        return None;
    }
    let there = path.ancestors().find(|folder| folder.exists())?;
    let missing = path.strip_prefix(there).ok()?;
    let there = dunce::canonicalize(there).ok()?;
    let own = device(&there)?;
    let mount_point = there
        .ancestors()
        .take_while(|folder| device(folder) == Some(own))
        .last()?
        .to_path_buf();
    // Joining an empty rest would put a separator behind the folder.
    let path = if missing.as_os_str().is_empty() {
        there
    } else {
        there.join(missing)
    };
    Some(Mounted { path, mount_point })
}

#[cfg(test)]
mod tests {
    use super::{ensure_in_place, mounted_by};

    #[tokio::test]
    async fn a_name_that_leads_nowhere_is_not_in_place() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("payload.part");
        std::fs::write(&path, b"payload").expect("write");
        let open = std::fs::metadata(&path).expect("metadata");
        ensure_in_place(&path, &open).await.expect("it is there");
        std::fs::remove_file(&path).expect("remove");
        assert!(ensure_in_place(&path, &open).await.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn another_file_of_the_same_length_is_not_in_place() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("payload.part");
        std::fs::write(&path, b"payload").expect("write");
        let open = std::fs::File::open(&path).expect("open");
        std::fs::rename(&path, directory.path().join("beneath")).expect("move");
        std::fs::write(&path, b"PAYLOAD").expect("another");
        std::fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|other| other.set_modified(std::time::SystemTime::UNIX_EPOCH))
            .expect("its age");
        let open = open.metadata().expect("metadata");
        assert!(ensure_in_place(&path, &open).await.is_err());
    }

    #[test]
    fn the_mount_point_is_the_topmost_folder_of_the_same_device() {
        let directory = tempfile::tempdir().expect("tempdir");
        let base = dunce::canonicalize(directory.path()).expect("canonical");
        let drive = base.join("drive");
        std::fs::create_dir_all(drive.join("downloads")).expect("folders");
        let target = drive.join("downloads").join("release").join("sub");
        let with_drive = mounted_by(&target, |folder| {
            Some(if folder.starts_with(&drive) { 2 } else { 1 })
        })
        .expect("told");
        assert_eq!(with_drive.mount_point, drive);
        assert_eq!(with_drive.path, target);
        let without = mounted_by(&target, |_| Some(1)).expect("told");
        assert_ne!(without.mount_point, drive);
        assert!(drive.starts_with(&without.mount_point));
        assert_eq!(
            mounted_by(&target, |_| None),
            None,
            "a system that cannot tell"
        );
    }
}
