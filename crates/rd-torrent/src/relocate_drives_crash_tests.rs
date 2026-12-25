//! RD-1670-03 — a torrent move that is settled while one of its drives is missing. An unmounted
//! drive looks like an empty folder: nothing seems to be there that would have to be brought back or
//! removed. The move has to be remembered until the drive is there again.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use rd_core::failpoint::FailpointGuard;

use super::{drives::pretend, tests::Seed};
use crate::registry::TorrentPhase;

/// Longest a test waits for a state it asserts.
const WITHIN: Duration = Duration::from_secs(20);

/// A folder of the test that is the mount point of a drive.
struct Drive(PathBuf);

impl Drive {
    fn at(mount_point: &Path) -> Self {
        std::fs::create_dir_all(mount_point).expect("mount point");
        pretend::mounted(mount_point, true);
        Self(mount_point.to_path_buf())
    }

    fn content(&self) -> PathBuf {
        self.0.with_extension("unplugged")
    }

    /// Takes what is on the drive away and leaves its mount point.
    fn unplug(&self) {
        std::fs::rename(&self.0, self.content()).expect("unplug");
        std::fs::create_dir(&self.0).expect("the empty mount point");
        pretend::mounted(&self.0, false);
    }

    fn plug_in(&self) {
        std::fs::remove_dir_all(&self.0).expect("the mount point");
        std::fs::rename(self.content(), &self.0).expect("plug in");
        pretend::mounted(&self.0, true);
    }
}

/// Moves the seed to `to` as far as `point`.
async fn stopped_at(point: &str, seed: &Seed, to: &Path) {
    let guard = FailpointGuard::once(point);
    let moved = seed.service.relocate(seed.id, to.to_path_buf()).await;
    assert!(moved.is_err());
    assert!(guard.fired(), "the crash point was never reached");
    assert!(Seed::holds_both(to), "the files were not placed");
}

/// Puts the originals back that a copy to another drive leaves: here every file was renamed.
fn as_copied(from: &Path, to: &Path) {
    std::fs::create_dir_all(from.join("sub")).expect("old folder");
    for file in [
        Path::new("a.bin").to_path_buf(),
        Path::new("sub").join("b.bin"),
    ] {
        std::fs::copy(to.join(&file), from.join(&file)).expect("original");
    }
}

/// The supervisor's passes, until the move is settled and the torrent seeds.
async fn until_settled(seed: &Seed) {
    let deadline = tokio::time::Instant::now() + WITHIN;
    loop {
        seed.service.retry_dropped_seeds();
        let settled = seed.service.job_state(seed.id).await.relocation.is_none();
        if settled && seed.phase().await == Some(TorrentPhase::Seeding) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the move was not settled"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The originals stayed, so the torrent seeds on without the drive its copy is on; the copy is
/// remembered and goes as soon as the drive is back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_on_a_missing_target_drive_is_remembered() {
    let mut seed = Seed::new().await;
    let drive = Drive::at(seed.to.parent().expect("archive"));
    stopped_at("torrent.before_relocation_commit", &seed, &seed.to).await;
    as_copied(&seed.from, &seed.to);
    drive.unplug();

    seed.restart().await;

    let state = seed.service.job_state(seed.id).await;
    assert!(state.relocation.is_some(), "the copy is forgotten");
    assert!(state.relocation_error.is_some(), "the reason was not kept");
    assert_eq!(seed.phase().await, Some(TorrentPhase::Seeding));
    assert!(Seed::holds_both(&seed.from));
    assert!(!seed.to.exists(), "created below the mount point");
    let elsewhere = seed.scratch.0.join("elsewhere").join("Release");
    let again = seed.service.relocate(seed.id, elsewhere).await;
    assert!(again.is_err(), "another move took the place of this one");
    assert!(seed.service.job_state(seed.id).await.relocation.is_some());

    drive.plug_in();
    until_settled(&seed).await;
    assert!(!seed.to.exists(), "the copy was left on the drive");
    assert!(Seed::holds_both(&seed.from), "the originals are gone");
    assert_eq!(seed.destination().await, seed.from);
}

/// Both folders are on the missing drive, and the files were renamed: they are nowhere else.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_only_files_on_a_missing_drive_are_not_given_up() {
    let mut seed = Seed::new().await;
    let drive = Drive::at(seed.from.parent().expect("downloads"));
    let to = seed.from.with_file_name("Moved");
    stopped_at("torrent.before_relocation_commit", &seed, &to).await;
    drive.unplug();

    seed.restart().await;

    let state = seed.service.job_state(seed.id).await;
    assert!(state.relocation.is_some(), "the files are forgotten");
    assert_eq!(seed.phase().await, None, "added where its files are not");
    assert!(!seed.from.exists(), "created below the mount point");

    drive.plug_in();
    until_settled(&seed).await;
    assert!(Seed::holds_both(&seed.from), "the files did not come back");
    assert!(!to.exists(), "something was left in the new folder");
}

/// The package names the new folder already, and the drive the originals are on is missing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn originals_on_a_missing_drive_are_remembered() {
    let mut seed = Seed::new().await;
    let drive = Drive::at(seed.from.parent().expect("downloads"));
    stopped_at("torrent.after_relocation_commit", &seed, &seed.to).await;
    as_copied(&seed.from, &seed.to);
    drive.unplug();

    seed.restart().await;

    let state = seed.service.job_state(seed.id).await;
    assert!(state.relocation.is_some(), "the originals are forgotten");
    assert_eq!(seed.phase().await, Some(TorrentPhase::Seeding));
    assert!(Seed::holds_both(&seed.to));

    drive.plug_in();
    until_settled(&seed).await;
    assert!(!seed.from.exists(), "the originals were left on the drive");
    assert!(Seed::holds_both(&seed.to), "the moved files are gone");
    assert_eq!(seed.destination().await, seed.to);
}
