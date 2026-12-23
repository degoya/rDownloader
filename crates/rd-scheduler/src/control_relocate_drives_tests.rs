//! RD-1640-06 — package moves between two drives, one of which is slow or does not answer.
//!
//! `/dev/shm` is a file system of its own on every Linux, so a rename between it and the
//! temporary folder is refused as it is between two disks, and the move copies. The slow drive is
//! a named pipe under the payload's name: the copy reads from it until the test ends it.

use std::{
    io::Write as _,
    path::{Path, PathBuf},
    time::Duration,
};

use rd_core::{DownloadFile, DownloadState, PackageState};

use crate::{
    SchedulerHandle,
    common::row,
    pattern_server::{file_spec, package_of, scheduler},
};

/// Long enough for a machine with work; every wait ends as soon as its state is there.
const SOON: Duration = Duration::from_secs(20);

fn other_drive() -> tempfile::TempDir {
    tempfile::tempdir_in("/dev/shm").expect("a folder on the second file system")
}

/// A file that is not read to its end before [`Slow::finish`]. Dropped, it ends as well, so a
/// failed test leaves no thread waiting.
struct Slow(std::fs::File);

impl Slow {
    fn at(path: &Path) -> Self {
        let made = std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .expect("mkfifo");
        assert!(made.success(), "no pipe at {}", path.display());
        // Open for both, so that neither side waits for the other to open it.
        let pipe = std::fs::File::options()
            .read(true)
            .write(true)
            .open(path)
            .expect("open the pipe");
        Self(pipe)
    }

    fn finish(mut self, bytes: &[u8]) {
        self.0.write_all(bytes).expect("the rest of the file");
    }
}

/// A package of its own below `base` whose one file, `release.bin`, finished; and its folder.
async fn finished(
    scheduler: &SchedulerHandle,
    database: &rd_db::Database,
    base: &Path,
) -> (DownloadFile, PathBuf) {
    let link = "http://127.0.0.1:9/release.bin".parse().expect("url");
    let (files, folder) = package_of(scheduler, base, vec![file_spec("release.bin", &link)]).await;
    let file = files.into_iter().next().expect("one file");
    for state in [
        DownloadState::Downloading,
        DownloadState::Verifying,
        DownloadState::Completed,
    ] {
        database
            .transition_download(file.id, state)
            .await
            .expect("finish the file");
    }
    database
        .set_package_state(file.package_id, PackageState::Completed, None, None, None)
        .await
        .expect("package state");
    std::fs::create_dir_all(&folder).expect("folder");
    (file, folder)
}

/// Points the package of `file` at `to`, as a category change does.
async fn point_at(database: &rd_db::Database, file: &DownloadFile, to: &Path) {
    database
        .update_packages(
            vec![file.package_id],
            rd_db::PackageChange {
                category: Some(rd_db::CategoryAssignment {
                    category_id: None,
                    destinations: std::collections::HashMap::from([(
                        file.package_id,
                        to.to_string_lossy().into_owned(),
                    )]),
                }),
                ..Default::default()
            },
        )
        .await
        .expect("category change");
}

async fn eventually(what: &str, mut condition: impl AsyncFnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + SOON;
    while !condition().await {
        assert!(tokio::time::Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Waits until a copy into `folder` has begun: its temporary name is there.
async fn copying_into(folder: &Path) {
    eventually("the copy begins", async || {
        std::fs::read_dir(folder).is_ok_and(|entries| {
            entries
                .flatten()
                .any(|entry| entry.file_name().to_string_lossy().ends_with(".rdmove"))
        })
    })
    .await;
}

async fn move_recorded(database: &rd_db::Database, file: &DownloadFile) -> bool {
    database
        .package_previous_destination(file.package_id)
        .await
        .expect("previous destination")
        .is_some()
}

/// While a file is copied to another drive its folder there serves other files, and one that
/// takes the same name meanwhile keeps it.
#[tokio::test]
async fn a_copy_to_another_drive_leaves_the_folder_to_others_and_overwrites_none() {
    let (here, there) = (tempfile::tempdir().expect("temp"), other_drive());
    let (scheduler, database) = scheduler(here.path()).await;
    let (file, folder) = finished(&scheduler, &database, here.path()).await;
    let slow = Slow::at(&folder.join("release.bin"));
    let to = there.path().join("films");
    std::fs::create_dir_all(&to).expect("target");
    point_at(&database, &file, &to).await;
    let moving = tokio::spawn({
        let (scheduler, package) = (scheduler.clone(), file.package_id);
        async move { scheduler.relocate_package(package).await }
    });
    copying_into(&to).await;

    let turn = tokio::time::timeout(SOON, scheduler.folder_turn(&to))
        .await
        .expect("the folder is held for as long as the copy takes");
    std::fs::write(to.join("other.part"), "the other file").expect("other");
    std::fs::rename(to.join("other.part"), to.join("release.bin")).expect("its rename");
    drop(turn);
    assert!(folder.join("release.bin").exists(), "the original is gone");

    slow.finish(b"the moved file");
    moving.await.expect("task").expect("move");
    let moved = row(&database, file.id).await;
    let read = |name: &str| std::fs::read_to_string(to.join(name)).expect("a file");
    assert_eq!(read("release.bin"), "the other file", "overwritten");
    assert_eq!(read(&moved.file_name), "the moved file");
    assert_ne!(moved.file_name, "release.bin");
    assert_eq!(std::fs::read_dir(&to).expect("list").count(), 2);
    assert!(!folder.exists(), "the original stayed behind");
}

/// A move to or from a drive that does not answer waits for it alone.
#[tokio::test]
async fn a_drive_that_does_not_answer_holds_no_move_between_other_drives() {
    let (here, there) = (tempfile::tempdir().expect("temp"), other_drive());
    let (scheduler, database) = scheduler(here.path()).await;
    let (stuck, folder) = finished(&scheduler, &database, &here.path().join("one")).await;
    let slow = Slow::at(&folder.join("release.bin"));
    let far = there.path().join("films");
    point_at(&database, &stuck, &far).await;
    let hanging = tokio::spawn({
        let (scheduler, package) = (scheduler.clone(), stuck.package_id);
        async move { scheduler.relocate_package(package).await }
    });
    copying_into(&far).await;

    let (other, folder) = finished(&scheduler, &database, &here.path().join("two")).await;
    std::fs::write(folder.join("release.bin"), "payload").expect("payload");
    let near = here.path().join("series");
    point_at(&database, &other, &near).await;
    tokio::time::timeout(SOON, scheduler.relocate_package(other.package_id))
        .await
        .expect("a move that has nothing to do with the hanging drive waited for it")
        .expect("move");
    assert_eq!(
        std::fs::read_to_string(near.join("release.bin")).expect("the moved file"),
        "payload"
    );
    assert!(!hanging.is_finished());

    slow.finish(b"at last");
    hanging.await.expect("task").expect("move");
    assert_eq!(
        std::fs::read_to_string(far.join("release.bin")).expect("the late file"),
        "at last"
    );
}

/// The same for the moves a start carries on: the first one hangs, the second one ends.
#[tokio::test]
async fn a_start_carries_on_the_other_moves_beside_a_hanging_one() {
    let (here, there) = (tempfile::tempdir().expect("temp"), other_drive());
    let (scheduler, database) = scheduler(here.path()).await;
    let mut packages = Vec::new();
    for name in ["one", "two"] {
        packages.push(finished(&scheduler, &database, &here.path().join(name)).await);
    }
    // The order in which the start reads them.
    packages.sort_by_key(|(file, _)| file.package_id.to_string());
    let [(stuck, slow_folder), (other, folder)] = &packages[..] else {
        panic!("two packages");
    };
    let slow = Slow::at(&slow_folder.join("release.bin"));
    std::fs::write(folder.join("release.bin"), "payload").expect("payload");
    let (far, near) = (there.path().join("films"), here.path().join("series"));
    point_at(&database, stuck, &far).await;
    point_at(&database, other, &near).await;

    let carrying = tokio::spawn({
        let scheduler = scheduler.clone();
        async move { scheduler.relocate_outstanding().await }
    });
    copying_into(&far).await;
    eventually("the other move ends", async || {
        !move_recorded(&database, other).await
    })
    .await;
    assert!(near.join("release.bin").exists());
    assert!(move_recorded(&database, stuck).await);

    slow.finish(b"at last");
    tokio::time::timeout(SOON, carrying)
        .await
        .expect("the hanging move ends with its drive")
        .expect("task");
    assert!(far.join("release.bin").exists());
}

/// The target drive goes while a file is on its way: what was written then lies on the disk below
/// its mount point, hidden once the drive is back, so the original must not go for it.
#[tokio::test]
async fn an_original_stays_when_the_target_drive_went_during_the_copy() {
    let (here, there) = (tempfile::tempdir().expect("temp"), other_drive());
    let (scheduler, database) = scheduler(here.path()).await;
    let (file, folder) = finished(&scheduler, &database, here.path()).await;
    let original = folder.join("release.bin");
    let slow = Slow::at(&original);
    let mounted = scheduler.drives.pretend_mounted(there.path());
    let to = there.path().join("films");
    point_at(&database, &file, &to).await;
    let moving = tokio::spawn({
        let (scheduler, package) = (scheduler.clone(), file.package_id);
        async move { scheduler.relocate_package(package).await }
    });
    copying_into(&to).await;

    mounted.store(false, std::sync::atomic::Ordering::SeqCst);
    slow.finish(b"payload");
    moving.await.expect("task").expect("move");
    assert!(original.exists(), "the only copy is on the wrong disk");
    assert!(move_recorded(&database, &file).await);

    // The drive is back, without what was written while it was gone.
    std::fs::remove_dir_all(&to).expect("hidden below the drive");
    std::fs::remove_file(&original).expect("the pipe");
    std::fs::write(&original, b"payload").expect("a plain file");
    mounted.store(true, std::sync::atomic::Ordering::SeqCst);
    eventually("the move goes on", async || {
        !move_recorded(&database, &file).await
    })
    .await;
    let moved = std::fs::read(to.join("release.bin")).expect("the moved file");
    assert_eq!(moved, b"payload");
    assert!(!folder.exists());
}
