//! File-system steps that have to survive a stop half-way: the switch of a restore
//! (`rd-backup`) and of a portable update (`rd-update`) are built from them (DB-07), and the
//! vault syncs its folder with [`sync_directory`] (DB-08). [`sync_file`] and
//! [`try_sync_directory`] are for files that were written by somebody else, an unpack program
//! among them, and whose source is about to go (RD-1650-25).
//!
//! Blocking calls: the callers run them before or outside the runtime's busy work, where a
//! wait on the disk is what they want.

use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

/// How often [`rename`] tries again while a handle is still being closed.
const RETRY_INTERVAL: Duration = Duration::from_millis(50);

/// How long [`sync_file`] waits on Windows for a file another program holds.
const HELD_WAIT: Duration = Duration::from_secs(5);

/// Whether anything is at `path`, a dangling link included.
#[must_use]
pub fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Removes the file, link or directory tree at `path`; nothing there is no error.
///
/// # Errors
///
/// When something is there and cannot be removed.
pub fn remove_any(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
    .with_context(|| format!("remove {}", path.display()))
}

/// Renames `from` to `to`, retrying a sharing or access violation on Windows for up to
/// `release_wait`.
///
/// On Windows a file stays locked until its last handle is closed: a database that failed to
/// open closes its handle on SQLite's worker thread shortly after the error came back, a process
/// that just ended or a virus scanner looking at a new executable holds its files a moment
/// longer. Elsewhere the first answer is the answer.
///
/// # Errors
///
/// When the rename fails, or still fails once `release_wait` is up.
pub fn rename(from: &Path, to: &Path, release_wait: Duration) -> Result<()> {
    let started = Instant::now();
    loop {
        match fs::rename(from, to) {
            Err(error)
                if cfg!(windows)
                    && matches!(error.raw_os_error(), Some(5 | 32))
                    && started.elapsed() < release_wait =>
            {
                std::thread::sleep(RETRY_INTERVAL);
            }
            result => {
                return result
                    .with_context(|| format!("move {} to {}", from.display(), to.display()));
            }
        }
    }
}

/// Makes a rename or a new file in `directory` durable. On Windows a directory cannot be opened
/// this way, and `MoveFileEx` without write-through is what there is.
pub fn sync_directory(directory: &Path) {
    let _ = try_sync_directory(directory);
}

/// [`sync_directory`] for a caller that has to know: `Ok` where the platform or the file system
/// has no such sync.
///
/// # Errors
///
/// When the directory cannot be opened or the sync failed.
pub fn try_sync_directory(directory: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        where_supported(fs::File::open(directory)?.sync_all())
    }
    #[cfg(not(unix))]
    {
        let _ = directory;
        Ok(())
    }
}

/// Writes what the system still holds of the file at `path` to the disk, whoever wrote it. `Ok`
/// where the file system has no such sync.
///
/// # Errors
///
/// When the file cannot be opened or the sync failed. The system reports a failed write once: a
/// second call can succeed although the bytes are lost.
pub fn sync_file(path: &Path) -> std::io::Result<()> {
    if cfg!(windows) {
        sync_through_writing_handle(path)
    } else {
        where_supported(fs::File::open(path)?.sync_all())
    }
}

/// Windows flushes a file only through a handle with write access, which a file marked read-only
/// does not give: the mark is taken off for the sync. Another program that holds the file, a virus
/// scanner after an unpack, gets [`HELD_WAIT`] to let go.
fn sync_through_writing_handle(path: &Path) -> std::io::Result<()> {
    let permissions = fs::metadata(path)?.permissions();
    if permissions.readonly() {
        let mut writable = permissions.clone();
        #[expect(
            clippy::permissions_set_readonly_false,
            reason = "used on Windows alone, where it is one attribute, and put back below"
        )]
        writable.set_readonly(false);
        fs::set_permissions(path, writable)?;
    }
    let started = Instant::now();
    let synced = loop {
        let result = fs::OpenOptions::new()
            .write(true)
            .open(path)
            .and_then(|file| file.sync_all());
        match result {
            Err(error)
                if cfg!(windows)
                    && error.raw_os_error() == Some(32)
                    && started.elapsed() < HELD_WAIT =>
            {
                std::thread::sleep(RETRY_INTERVAL);
            }
            result => break where_supported(result),
        }
    };
    if permissions.readonly() {
        fs::set_permissions(path, permissions)?;
    }
    synced
}

/// `result`, but `Ok` when it says that the file system has no sync at all.
fn where_supported(result: std::io::Result<()>) -> std::io::Result<()> {
    match result {
        Err(error) if has_no_sync(&error) => Ok(()),
        result => result,
    }
}

#[cfg(unix)]
fn has_no_sync(error: &std::io::Error) -> bool {
    use rustix::io::Errno;
    [Errno::INVAL, Errno::NOSYS, Errno::NOTSUP, Errno::OPNOTSUPP]
        .iter()
        .any(|code| error.raw_os_error() == Some(code.raw_os_error()))
}

#[cfg(not(unix))]
fn has_no_sync(error: &std::io::Error) -> bool {
    // ERROR_INVALID_FUNCTION and ERROR_NOT_SUPPORTED, as a network drive answers.
    matches!(error.raw_os_error(), Some(1 | 50))
}

/// Replaces `path` with `bytes` so a stop leaves either the old content or the new one: written
/// and synced beside it under `<name>.tmp`, renamed over it ([`rename`], with `release_wait`),
/// and the folder synced.
///
/// # Errors
///
/// When the temporary cannot be written or renamed.
pub fn write_atomically(path: &Path, bytes: &[u8], release_wait: Duration) -> Result<()> {
    let mut name = path.as_os_str().to_owned();
    name.push(".tmp");
    let temporary = std::path::PathBuf::from(name);
    {
        let mut file = fs::File::create(&temporary)
            .with_context(|| format!("create {}", temporary.display()))?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    rename(&temporary, path, release_wait)?;
    if let Some(parent) = path.parent() {
        sync_directory(parent);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_atomically_replaces_and_leaves_no_temporary() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("marker.json");
        write_atomically(&path, b"{\"a\":1}", Duration::ZERO).expect("first");
        write_atomically(&path, b"{\"a\":2}", Duration::ZERO).expect("second");
        assert_eq!(fs::read(&path).expect("read"), b"{\"a\":2}");
        assert!(!exists(&directory.path().join("marker.json.tmp")));
    }

    #[test]
    fn remove_any_takes_files_trees_and_nothing() {
        let directory = tempfile::tempdir().expect("tempdir");
        let tree = directory.path().join("tree");
        fs::create_dir_all(tree.join("inner")).expect("tree");
        fs::write(tree.join("inner/file"), b"x").expect("file");
        let file = directory.path().join("file");
        fs::write(&file, b"x").expect("file");
        remove_any(&tree).expect("tree");
        remove_any(&file).expect("file");
        remove_any(&directory.path().join("absent")).expect("absent");
        assert!(!exists(&tree) && !exists(&file));
    }
    #[test]
    fn a_file_somebody_else_wrote_and_its_folder_are_synced() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("film.mkv");
        fs::write(&path, b"film").expect("file");
        sync_file(&path).expect("file");
        try_sync_directory(directory.path()).expect("folder");
        assert!(sync_file(&directory.path().join("absent")).is_err());
        #[cfg(unix)]
        assert!(try_sync_directory(&directory.path().join("absent")).is_err());
    }

    #[test]
    fn a_file_marked_read_only_is_synced_and_stays_so() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("film.mkv");
        fs::write(&path, b"film").expect("file");
        let writable = fs::metadata(&path).expect("metadata").permissions();
        let mut permissions = writable.clone();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions.clone()).expect("read-only");

        sync_file(&path).expect("sync");
        sync_through_writing_handle(&path).expect("sync as on Windows");

        assert_eq!(
            fs::metadata(&path).expect("metadata").permissions(),
            permissions
        );
        // Windows deletes no file with the mark, so the folder of the test would stay.
        fs::set_permissions(&path, writable).expect("writable");
    }

    #[cfg(unix)]
    #[test]
    fn only_a_file_system_without_a_sync_is_no_failure() {
        use rustix::io::Errno;
        let answer = |code: Errno| {
            where_supported(Err(std::io::Error::from_raw_os_error(code.raw_os_error())))
        };
        for without in [Errno::INVAL, Errno::NOSYS, Errno::NOTSUP] {
            assert!(answer(without).is_ok(), "{without}");
        }
        for failure in [Errno::IO, Errno::NOSPC, Errno::ACCESS] {
            assert!(answer(failure).is_err(), "{failure}");
        }
    }
}
