//! What a package's files were made from goes only once those files are on the disk (RD-1650-25).
//!
//! An unpacked file is written into the system's memory first. Deleting its archive right after
//! the unpack could reach the disk before the file did, and a power cut in between left neither.
//! So before a volume, a PAR2 file or a recording's segment is deleted, the files that came out of
//! it are synced, whoever wrote them, and then the folders that hold them. Nothing is synced where
//! nothing is deleted.
//!
//! A sync that fails keeps the source. The system reports a lost write once and answers the next
//! sync of that file with success, so a failure holds for the rest of the run ([`Unsynced`]), and
//! for a run that takes up a stopped one.

use std::{
    collections::{BTreeSet, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use anyhow::{Context as _, Result};
use tokio_util::sync::CancellationToken;

use crate::{
    Inner,
    package_job::Run,
    steps::{Outcome, codes, truncate},
    upload_shared::files_to_upload,
};

/// How many files are synced at once. A file system with a journal writes the entries of files that
/// wait together in one go, which is most of the time with many small ones; a large file is written
/// as one stretch either way.
const AT_ONCE: usize = 8;

/// What brings a file or a folder to the disk; a test puts its own in to see the order.
pub(crate) trait DiskSync: Send + Sync {
    fn file(&self, path: &Path) -> std::io::Result<()>;
    fn folder(&self, path: &Path) -> std::io::Result<()>;
}

/// The disk itself. A tree that only fits under `\\?\` is asked for by that form of its paths.
pub(crate) struct Disk;

impl DiskSync for Disk {
    fn file(&self, path: &Path) -> std::io::Result<()> {
        rd_files::durable::sync_file(&rd_files::long_path(path))
    }

    fn folder(&self, path: &Path) -> std::io::Result<()> {
        rd_files::durable::try_sync_directory(&rd_files::long_path(path))
    }
}

/// How a sync ended.
#[derive(Debug)]
pub(crate) enum Secured {
    /// Everything is on the disk; what it was made from may go.
    Done,
    /// The first file or folder that could not be synced, and why.
    Failed(String),
    /// The service is stopping. Not everything is on the disk.
    Stopped,
}

/// The first sync of a run that failed.
#[derive(Debug, Default)]
pub(crate) struct Unsynced(OnceLock<String>);

/// Syncs `files`, then `folders`, the folders of the files and those between them and `root`, the
/// innermost first. A stop takes effect between two files. A failure is noted in `unsynced`.
pub(crate) async fn secure(
    inner: &Inner,
    unsynced: &Unsynced,
    root: &Path,
    files: Vec<PathBuf>,
    folders: Vec<PathBuf>,
) -> Result<Secured> {
    let (disk, stop) = (Arc::clone(&inner.disk), inner.shutdown.clone());
    let root = root.to_path_buf();
    let secured = tokio::task::spawn_blocking(move || {
        let folders = folders_up_to(&root, &files, &folders);
        match each(&files, &stop, |path| disk.file(path)) {
            Secured::Done => each(&folders, &stop, |path| disk.folder(path)),
            ended => ended,
        }
    })
    .await
    .context("sync unpacked files")?;
    if let Secured::Failed(detail) = &secured {
        tracing::warn!(%detail, "unpacked files could not be synced; what they came from stays");
        let _ = unsynced.0.set(detail.clone());
    }
    Ok(secured)
}

/// Syncs what the package's archives brought and, where it was `repaired`, every finished file in
/// its folder: what a PAR2 file or an archive the clean-up takes can have been needed for. Files of
/// `leaving` are about to go themselves.
///
/// A failure before this one is the answer to it: see the module.
pub(crate) async fn secure_package(
    run: &Run<'_>,
    repaired: bool,
    leaving: &[PathBuf],
) -> Result<Secured> {
    let database = &run.inner.database;
    if let Some(detail) = run.unsynced.0.get() {
        return Ok(Secured::Failed(detail.clone()));
    }
    if run.resuming {
        let steps = database.list_postprocess_steps(&run.owner).await?;
        let failed = steps
            .into_iter()
            .find(|step| step.code.as_deref() == Some(codes::SYNC_FAILED));
        if let Some(mut step) = failed {
            let detail = step.params.remove("detail").unwrap_or_default();
            return Ok(Secured::Failed(detail));
        }
    }
    let mut files = database
        .unpacked_files(run.package_id, &run.directory)
        .await?;
    if repaired {
        // Without what is still being written, another package's in a shared folder for one.
        let names = files_to_upload(&run.directory).await;
        files.extend(names.iter().map(|name| run.directory.join(name)));
    }
    let leaving: HashSet<PathBuf> = leaving.iter().cloned().collect();
    let files = tokio::task::spawn_blocking(move || {
        // A recorded file can be gone since, an inner archive for one.
        files.retain(|path| {
            !leaving.contains(path)
                && std::fs::symlink_metadata(path).is_ok_and(|there| there.is_file())
        });
        files.sort();
        files.dedup();
        files
    })
    .await
    .context("look for the files to sync")?;
    secure(run.inner, &run.unsynced, &run.directory, files, Vec::new()).await
}

/// Whether nothing is left under the names in `paths`, files of the package in `directory`. `false`
/// as well when the folder is not there: its drive can be missing (RD-1650-31).
pub(crate) async fn all_gone(directory: &Path, paths: Vec<PathBuf>) -> Result<bool> {
    let directory = directory.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let gone = |path: &PathBuf| {
            std::fs::symlink_metadata(path)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        };
        directory.is_dir() && paths.iter().all(gone)
    })
    .await
    .context("look for deleted files")
}

/// What the step says that would have deleted: its files stay, and why.
pub(crate) fn kept(detail: impl AsRef<str>) -> Outcome<'static> {
    let detail = truncate(detail);
    let message = format!(
        "the new files could not be written to the drive safely, so what they were made from stays: {detail}"
    );
    Outcome::new(codes::SYNC_FAILED, &[("detail", detail)], message)
}

/// `folders`, the folders of `files` and every folder from there up to `root`, the innermost first.
fn folders_up_to(root: &Path, files: &[PathBuf], folders: &[PathBuf]) -> Vec<PathBuf> {
    let mut all = BTreeSet::new();
    let holding = files.iter().filter_map(|file| file.parent());
    for folder in folders.iter().map(PathBuf::as_path).chain(holding) {
        let mut next = Some(folder);
        while let Some(current) = next {
            if !all.insert(current.to_path_buf()) || current == root || !current.starts_with(root) {
                break;
            }
            next = current.parent();
        }
    }
    // A folder sorts before what is in it.
    all.into_iter().rev().collect()
}

/// Runs `sync` over `paths`, [`AT_ONCE`] at a time, until one fails or a stop is asked for.
fn each(
    paths: &[PathBuf],
    stop: &CancellationToken,
    sync: impl Fn(&Path) -> std::io::Result<()> + Sync,
) -> Secured {
    let next = AtomicUsize::new(0);
    let failed = OnceLock::new();
    std::thread::scope(|scope| {
        for _ in 0..AT_ONCE.min(paths.len()) {
            scope.spawn(|| {
                while failed.get().is_none() && !stop.is_cancelled() {
                    let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        break;
                    };
                    if let Err(error) = sync(path) {
                        let _ = failed.set(format!("{}: {error}", path.display()));
                    }
                }
            });
        }
    });
    // Every path that was taken was synced: a worker looks for a stop before it takes one.
    let all = next.into_inner() >= paths.len();
    match failed.into_inner() {
        Some(detail) => Secured::Failed(detail),
        None if all => Secured::Done,
        None => Secured::Stopped,
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::folders_up_to;

    #[test]
    fn folders_come_innermost_first_and_end_at_the_package() {
        let files = ["/dl/p/a.txt", "/dl/p/x/y/b.txt"].map(PathBuf::from);
        let folders = [PathBuf::from("/dl/p/empty")];
        let found = folders_up_to(Path::new("/dl/p"), &files, &folders);
        assert_eq!(
            found,
            ["/dl/p/x/y", "/dl/p/x", "/dl/p/empty", "/dl/p"].map(PathBuf::from)
        );
    }
}
