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
//! that would ask for it. So is a move that could not carry everything over (RD-1640-06): a share
//! that answers with errors, and every drive on Windows, is not known to be missing. It is tried
//! again after a minute, and then after twice as long each time, up to a quarter of an hour. A
//! restart carries on every recorded move by itself.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use anyhow::Result;
use rd_core::{
    DownloadFile, DownloadId, DownloadState, Failure, FailureKind, PackageId, SignedDuration,
    Timestamp,
};
use rd_files::Mounted;

use crate::{SchedulerHandle, move_turns::Turns};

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

/// How often the wait of a move that failed doubles: 16 minutes at most.
const DOUBLED_AT_MOST: u32 = 4;

/// The mount points package folders were seen on.
#[derive(Default)]
pub(crate) struct Drives {
    seen: Mutex<BTreeSet<PathBuf>>,
    /// The missing ones by their mount point.
    away: Mutex<HashMap<PathBuf, Away>>,
    /// The packages whose move waits for a drive or failed.
    moves: Mutex<HashMap<PackageId, WaitingMove>>,
    /// One look at a folder at a time for those that lie beside each other: a drive that does
    /// not answer keeps one thread, and not one for every package on it.
    looks: Turns<PathBuf>,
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

/// A package move somebody has to ask for again.
struct WaitingMove {
    /// It waits for a drive that is known to be missing.
    drive_missing: bool,
    /// How many passes in a row did not carry everything over.
    failures: u32,
    due: tokio::time::Instant,
    /// The files whose failure is in the storage history already: one line each, not one with
    /// every attempt.
    recorded: HashSet<DownloadId>,
}

impl Default for WaitingMove {
    fn default() -> Self {
        Self {
            drive_missing: false,
            failures: 0,
            due: tokio::time::Instant::now(),
            recorded: HashSet::new(),
        }
    }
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

    fn waiting(&self) -> MutexGuard<'_, HashMap<PackageId, WaitingMove>> {
        self.moves.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Nobody has to ask for the move of `package_id` again: it is done, or somebody will.
    pub(crate) fn move_goes_on(&self, package_id: PackageId) {
        self.waiting().remove(&package_id);
    }

    /// The move of `package_id` waits for a drive; `true` when that is new.
    fn move_waits(&self, package_id: PackageId) -> bool {
        let mut moves = self.waiting();
        let waiting = moves.entry(package_id).or_default();
        waiting.due = tokio::time::Instant::now();
        !std::mem::replace(&mut waiting.drive_missing, true)
    }

    /// A pass over `package_id` left something behind that has to be tried again.
    pub(crate) fn move_failed(&self, package_id: PackageId) {
        let mut moves = self.waiting();
        let waiting = moves.entry(package_id).or_default();
        waiting.due = tokio::time::Instant::now()
            + MOVES_EVERY * (1_u32 << waiting.failures.min(DOUBLED_AT_MOST));
        waiting.failures = waiting.failures.saturating_add(1);
    }

    /// Whether the failure to move `file` is in the storage history since the move waits.
    pub(crate) fn failure_recorded(&self, package_id: PackageId, file: DownloadId) -> bool {
        self.waiting()
            .get(&package_id)
            .is_some_and(|waiting| waiting.recorded.contains(&file))
    }

    pub(crate) fn record_failure(&self, package_id: PackageId, file: DownloadId) {
        self.waiting()
            .entry(package_id)
            .or_default()
            .recorded
            .insert(file);
    }

    fn due_moves(&self) -> Vec<PackageId> {
        let now = tokio::time::Instant::now();
        self.waiting()
            .iter()
            .filter(|(_, waiting)| waiting.due <= now)
            .map(|(package_id, _)| *package_id)
            .collect()
    }

    /// The drive `folder` is on, by its mount point; where that cannot be told, by the root of
    /// its path, which on Windows names the drive or the share. On a share that does not answer
    /// this takes as long as the share does.
    pub(crate) async fn drive_of(&self, folder: &Path) -> PathBuf {
        let beside = folder.parent().unwrap_or(folder).to_path_buf();
        let _one_look = self.looks.turn(beside).await;
        match self.look(folder).await {
            Some(now) => now.mount_point,
            None => folder.ancestors().last().unwrap_or(folder).to_path_buf(),
        }
    }

    /// Whether `one` and `other` are one folder ([`rd_files::same_folder`]). Each is looked at in
    /// its turn before that, so a share that does not answer keeps one thread here as well.
    pub(crate) async fn same_folder(&self, one: &Path, other: &Path) -> Result<bool> {
        for folder in [one, other] {
            self.drive_of(folder).await;
        }
        Ok(rd_files::same_folder(one, other).await?)
    }

    /// `drive` is a mount point for as long as the answer says so; everything else is on `/`.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn pretend_mounted(
        &self,
        drive: &Path,
    ) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        let mounted = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (there, drive) = (std::sync::Arc::clone(&mounted), drive.to_path_buf());
        *rd_testkit::lock(&self.pretend) = Some(std::sync::Arc::new(move |path: &Path| {
            let on_drive =
                there.load(std::sync::atomic::Ordering::SeqCst) && path.starts_with(&drive);
            Some(Mounted {
                path: path.to_path_buf(),
                mount_point: if on_drive {
                    drive.clone()
                } else {
                    PathBuf::from("/")
                },
            })
        }));
        mounted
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
    pub async fn missing_drive(&self, folder: &Path) -> Option<PathBuf> {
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
            if let Some(waiting) = self.drives.waiting().get_mut(&package_id) {
                waiting.drive_missing = false;
            }
            return false;
        };
        // Once, not with every look.
        if self.drives.move_waits(package_id) {
            tracing::warn!(
                %package_id,
                drive = %drive.display(),
                "a package move waits for the drive that is not mounted"
            );
        }
        true
    }

    /// Tries the package moves that wait for a drive or failed again, for as long as the service
    /// runs. With none it reads nothing. Each is a task of its own, so that one whose drive does
    /// not answer holds no other up, and one that is still under way is left alone.
    pub(crate) async fn retry_waiting_moves(self) {
        loop {
            tokio::select! {
                () = self.shutdown.cancelled() => return,
                () = tokio::time::sleep(MOVES_EVERY) => {}
            }
            for package_id in self.drives.due_moves() {
                if !self.move_turns.packages.taken(&package_id) {
                    self.relocate_in_background(package_id);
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
