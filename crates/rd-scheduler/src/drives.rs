//! The drives the package folders lie on, and noticing that one is gone (RD-1630-04).
//!
//! An unmounted drive leaves its mount point behind: an ordinary, empty folder on the disk
//! below. Everything that creates a missing folder and writes into it works there, so a
//! download went on on the system disk, out of sight as soon as the drive was back. The mount
//! points folders were seen on are remembered, and a folder that lies on a disk further up than
//! before is not written to.
//!
//! In memory only: a folder that was moved off its drive on purpose is accepted after a restart
//! of the service, and a drive that was missing since its start is not known to be missing. What
//! must not go wrong then either is the partial file, which `part_progress` looks after.
//!
//! A file whose drive is missing waits for it, however long that is: the wait is no attempt of
//! the file and no limit of its hoster. One look a minute per drive is enough for every file
//! that goes there, so a long list of them does not take the places of the files that can load
//! ([`Drives::is_away`]).
//!
//! A package move that waits for a drive is remembered here as well and tried again every minute
//! ([`SchedulerHandle::retry_waiting_moves`]): a package of finished files has nothing else left
//! that would ask for it. A restart carries on every recorded move by itself.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::Duration,
};

use anyhow::Result;
use rd_core::{
    DownloadFile, DownloadState, Failure, FailureKind, PackageId, SignedDuration, Timestamp,
};
use rd_files::Mounted;

use crate::SchedulerHandle;

/// The drive a download's folder lies on is not mounted.
pub(crate) const DRIVE_MISSING_CODE: &str = "download.drive_missing";

/// How long a file waits before the drive is looked for again.
const LOOK_AGAIN: SignedDuration = SignedDuration::from_secs(60);

/// How long one look at a missing drive holds for the other files on it. Less than the above, so
/// that the file that looked is offered its place again when its own wait is over.
const LOOK_HOLDS: SignedDuration = SignedDuration::from_secs(55);

/// How often the package moves that wait for a drive are tried again. The tests do not wait a
/// minute for it.
#[cfg(not(test))]
const MOVES_EVERY: Duration = Duration::from_secs(60);
#[cfg(test)]
const MOVES_EVERY: Duration = Duration::from_millis(50);

/// The mount points package folders were seen on.
#[derive(Default)]
pub(crate) struct Drives {
    seen: Mutex<BTreeSet<PathBuf>>,
    /// The missing ones by their mount point.
    away: Mutex<HashMap<PathBuf, Away>>,
    /// The packages whose move waits for a drive.
    moves: Mutex<HashSet<PackageId>>,
    /// What a test says instead of the file system.
    #[cfg(test)]
    pretend: Mutex<Option<Probe>>,
}

/// A drive that was looked for and not found.
struct Away {
    /// Until then nobody else has to look.
    look_again: Timestamp,
    /// The download folders on it that were asked about, as their packages name them.
    folders: HashSet<PathBuf>,
}

#[cfg(test)]
type Probe = std::sync::Arc<dyn Fn(&Path) -> Option<Mounted> + Send + Sync>;

impl Drives {
    /// The mount point `now` belongs below and is not on any more; otherwise its own is
    /// remembered.
    fn missing(&self, now: &Mounted) -> Option<PathBuf> {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        let gone = seen
            .iter()
            .filter(|drive| now.path.starts_with(drive))
            .find(|drive| **drive != now.mount_point && drive.starts_with(&now.mount_point))
            .cloned();
        if gone.is_none() {
            seen.insert(now.mount_point.clone());
            // Whatever is on it may be loaded again at once.
            self.away
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retain(|drive, _| !now.path.starts_with(drive));
        }
        gone
    }

    /// `drive`, which `folder` is on, was not there just now.
    fn not_found(&self, drive: &Path, folder: &Path, now: Timestamp) {
        let look_again = now + LOOK_HOLDS;
        let mut away = self.away.lock().unwrap_or_else(PoisonError::into_inner);
        let drive = away.entry(drive.to_path_buf()).or_insert_with(|| Away {
            look_again,
            folders: HashSet::new(),
        });
        drive.look_again = look_again;
        drive.folders.insert(folder.to_path_buf());
    }

    /// Whether the drive of `folder` was missing at the last look and the next one is not due
    /// yet. A folder nobody asked about is not known to be on it.
    pub(crate) fn is_away(&self, folder: &Path, now: Timestamp) -> bool {
        self.away
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .any(|drive| now < drive.look_again && drive.folders.contains(folder))
    }

    /// The move of `package_id` does not wait for a drive any more, or is done.
    pub(crate) fn move_goes_on(&self, package_id: PackageId) {
        self.moves
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&package_id);
    }

    fn waiting_moves(&self) -> Vec<PackageId> {
        self.moves
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .copied()
            .collect()
    }

    async fn look(&self, folder: &Path) -> Option<Mounted> {
        #[cfg(test)]
        {
            let pretend = rd_testkit::lock(&self.pretend).clone();
            if let Some(pretend) = pretend {
                return pretend(folder);
            }
        }
        let folder = folder.to_path_buf();
        tokio::task::spawn_blocking(move || rd_files::mounted(&folder))
            .await
            .ok()
            .flatten()
    }
}

/// Whether `file` waits for its drive.
pub(crate) fn waits(file: &DownloadFile) -> bool {
    file.state == DownloadState::RetryWait
        && file
            .last_error
            .as_ref()
            .is_some_and(|failure| failure.code.as_deref() == Some(DRIVE_MISSING_CODE))
}

impl SchedulerHandle {
    /// The mount point of the drive `folder` was on and is not on now. `None` while it is
    /// there, and where it cannot be told.
    pub(crate) async fn missing_drive(&self, folder: &Path) -> Option<PathBuf> {
        if folder.as_os_str().is_empty() {
            return None;
        }
        let now = self.drives.look(folder).await?;
        self.drives.missing(&now)
    }

    /// The drive that is missing on either side of a package move. An unmounted one looks like
    /// an empty folder: from there the move would end with nothing carried over, and into there
    /// it would fill the disk below.
    async fn missing_drive_of(&self, origins: &[PathBuf], to: &Path) -> Option<PathBuf> {
        for folder in origins.iter().map(PathBuf::as_path).chain([to]) {
            let missing = self.missing_drive(folder).await;
            if missing.is_some() {
                return missing;
            }
        }
        None
    }

    /// Whether a file has to be left where it is among `origins`, because a drive is missing.
    pub(crate) async fn waits_for_drive_of(&self, origins: &[PathBuf], to: &Path) -> bool {
        self.missing_drive_of(origins, to).await.is_some()
    }

    /// Whether the move of `package_id` has to wait for a drive; one that has to is tried again
    /// by [`Self::retry_waiting_moves`].
    pub(crate) async fn move_waits_for_drive(
        &self,
        package_id: PackageId,
        origins: &[PathBuf],
        to: &Path,
    ) -> bool {
        let Some(drive) = self.missing_drive_of(origins, to).await else {
            self.drives.move_goes_on(package_id);
            return false;
        };
        let first = self
            .drives
            .moves
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(package_id);
        // Once, not with every look.
        if first {
            tracing::warn!(
                %package_id,
                drive = %drive.display(),
                "a package move waits for the drive that is not mounted"
            );
        }
        true
    }

    /// Tries the package moves that wait for a drive again, one after the other, for as long as
    /// the service runs. With none it reads nothing. Each takes the turn of the moves like any
    /// other caller's, so no two of one package run at once, and a pass that takes long only
    /// puts the next one off.
    pub(crate) async fn retry_waiting_moves(self) {
        loop {
            tokio::select! {
                () = self.shutdown.cancelled() => return,
                () = tokio::time::sleep(MOVES_EVERY) => {}
            }
            for package_id in self.drives.waiting_moves() {
                if self.shutdown.is_cancelled() {
                    return;
                }
                if let Err(error) = self.relocate_package(package_id).await {
                    tracing::warn!(
                        %package_id,
                        %error,
                        "a package move that waited for a drive was not completed"
                    );
                }
            }
        }
    }

    /// Why an attempt on `file` must not start now: the drive its folder is on is missing.
    pub(crate) async fn waits_for_drive(&self, file: &DownloadFile) -> Result<Option<Failure>> {
        let Some(package) = self.database.get_package(file.package_id).await? else {
            return Ok(None);
        };
        let folder = Path::new(&package.destination);
        let Some(drive) = self.missing_drive(folder).await else {
            return Ok(None);
        };
        self.drives.not_found(&drive, folder, Timestamp::now());
        tracing::warn!(
            download_id = %file.id,
            drive = %drive.display(),
            "the drive of the download folder is not mounted; nothing is written below its mount point"
        );
        let path = drive.to_string_lossy().into_owned();
        Ok(Some(
            Failure::coded(
                FailureKind::Transient {
                    retry_after_seconds: Some(LOOK_AGAIN.as_secs().unsigned_abs()),
                },
                DRIVE_MISSING_CODE,
                format!("the drive mounted at {path} is missing"),
            )
            .with_param("path", path),
        ))
    }

    /// `failure`, or the missing drive when that is what is behind it. A file that cannot be read,
    /// written or renamed is an error for good only on a drive that is there; an error without a
    /// code is one that ended the attempt before anybody classified it, a folder that could not
    /// be created for one. What the source answered stays what it is.
    pub(crate) async fn or_missing_drive(
        &self,
        file: &DownloadFile,
        failure: Failure,
    ) -> Result<Failure> {
        let unclassified =
            failure.code.is_none() && matches!(failure.category, FailureKind::Transient { .. });
        if failure.code.as_deref() == Some(DRIVE_MISSING_CODE)
            || !(unclassified || crate::mirrors::is_local(&failure))
        {
            return Ok(failure);
        }
        Ok(self.waits_for_drive(file).await?.unwrap_or(failure))
    }

    /// Lets `file` wait for its drive, with `failure` as the reason its row shows: no attempt is
    /// counted, whatever the retry settings are, and the next look is a minute away.
    pub(crate) async fn wait_for_drive(&self, file: &DownloadFile, failure: Failure) -> Result<()> {
        self.database
            .wait_uncounted(file.id, failure, Timestamp::now() + LOOK_AGAIN)
            .await?;
        // A pause or a cancel that came while the drive was looked for, which takes long on a
        // network share that does not answer.
        if self.active.lock().await.reasons.contains_key(&file.id) {
            return crate::worker::transition_stopped(self, file).await;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "drives_tests.rs"]
mod tests;
