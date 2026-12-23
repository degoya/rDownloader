//! RD-1630-04 — nothing is written below the mount point of a drive that is gone.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use rd_core::{DownloadFile, DownloadState, Failure, SignedDuration, Timestamp};
use rd_files::Mounted;

use super::{DRIVE_MISSING_CODE, Drives};
use crate::{
    common::row,
    pattern_server::{
        PatternServer, assert_intact, file_spec, half_loaded, package, package_of, scheduler, until,
    },
};

fn on(path: &Path, mount_point: &Path) -> Mounted {
    Mounted {
        path: path.to_path_buf(),
        mount_point: mount_point.to_path_buf(),
    }
}

/// `drive` is a mount point for as long as the answer says so; everything else is on `base`.
fn pretend(drives: &Drives, base: &Path, drive: &Path) -> Arc<AtomicBool> {
    let mounted = Arc::new(AtomicBool::new(true));
    let (base, drive) = (base.to_path_buf(), drive.to_path_buf());
    let there = Arc::clone(&mounted);
    *rd_testkit::lock(&drives.pretend) = Some(Arc::new(move |path: &Path| {
        let on_drive = there.load(Ordering::SeqCst) && path.starts_with(&drive);
        Some(on(path, if on_drive { &drive } else { &base }))
    }));
    mounted
}

#[test]
fn a_folder_is_missed_only_on_a_drive_it_was_seen_on() {
    let drives = Drives::default();
    let (root, nas, other) = (Path::new("/"), Path::new("/mnt/nas"), Path::new("/home/a"));
    let folder = nas.join("downloads");
    assert_eq!(
        drives.missing(&on(&folder, root)),
        None,
        "never seen on a drive"
    );
    assert_eq!(
        drives.missing(&on(&folder, nas)),
        None,
        "the drive is there"
    );
    assert_eq!(drives.missing(&on(&folder, root)), Some(nas.to_path_buf()));
    assert_eq!(drives.missing(&on(other, root)), None, "another folder");
    // A second drive mounted further down is no reason to miss the first one.
    let below = folder.join("films");
    assert_eq!(drives.missing(&on(&below, &below)), None);
    assert_eq!(drives.missing(&on(&folder, nas)), None, "it is back");
}

#[tokio::test]
async fn a_download_waits_for_its_drive_and_creates_nothing_without_it() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let server = PatternServer::start().await;
    let (files, folder) =
        package(&scheduler, directory.path(), &[server.link("release.bin")]).await;
    let mounted = pretend(
        &scheduler.drives,
        directory.path(),
        &directory.path().join("storage"),
    );
    assert_eq!(scheduler.missing_drive(&folder).await, None);

    mounted.store(false, Ordering::SeqCst);
    let _ = std::fs::remove_dir_all(directory.path().join("storage"));
    scheduler.resume(files[0].id).await.expect("resume");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    let failure = loop {
        let row = row(&database, files[0].id).await;
        if let Some(failure) = row.last_error {
            break failure;
        }
        assert!(tokio::time::Instant::now() < deadline, "{:?}", row.state);
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert_eq!(failure.code.as_deref(), Some(DRIVE_MISSING_CODE));
    assert!(
        !directory.path().join("storage").exists(),
        "something was created below the mount point"
    );
    assert_eq!(server.starts(), Vec::<u64>::new(), "nothing was fetched");

    mounted.store(true, Ordering::SeqCst);
    scheduler.resume(files[0].id).await.expect("retry");
    until(&database, files[0].id, DownloadState::Completed).await;
    assert_intact(&server, &folder.join("release.bin")).await;
}

#[tokio::test]
async fn a_package_move_waits_on_either_side() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, _database) = scheduler(directory.path()).await;
    let (home, drive) = (
        directory.path().join("home"),
        directory.path().join("drive"),
    );
    let mounted = pretend(&scheduler.drives, directory.path(), &drive);
    let from: Vec<PathBuf> = vec![home.join("release")];
    let to = drive.join("release");
    assert!(!scheduler.waits_for_drive_of(&from, &to).await);
    mounted.store(false, Ordering::SeqCst);
    assert!(scheduler.waits_for_drive_of(&from, &to).await);
    assert!(scheduler.waits_for_drive_of(&[to], &from[0]).await);
}

/// Waits until the attempt on `file` has ended and let go of it.
async fn attempt_over(scheduler: &crate::SchedulerHandle, file: &DownloadFile) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while scheduler.active.lock().await.untouchable(&file.id) {
        assert!(tokio::time::Instant::now() < deadline, "still running");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// Lets the attempt `waiting` is due for happen now, with the clock of a dispatch pass set to
/// its due time, and answers the row once that attempt has written it.
async fn at_its_due_time(
    scheduler: &crate::SchedulerHandle,
    database: &rd_db::Database,
    waiting: &DownloadFile,
) -> DownloadFile {
    let due = waiting.next_retry_at.expect("a next look");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        scheduler
            .dispatch_pass(due, &mut std::collections::HashMap::new())
            .await
            .expect("dispatch pass");
        let row = row(database, waiting.id).await;
        if row.next_retry_at != Some(due) || row.state != DownloadState::RetryWait {
            return row;
        }
        assert!(tokio::time::Instant::now() < deadline, "never looked again");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// The drive is gone for more looks than there are retries, here with none at all: the file
/// waits, spends neither a retry nor a hoster's limit wait, and loads when the drive is back.
#[tokio::test]
async fn a_missing_drive_is_waited_for_without_spending_a_retry() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let server = PatternServer::start().await;
    let (files, folder) =
        package(&scheduler, directory.path(), &[server.link("release.bin")]).await;
    let mounted = pretend(
        &scheduler.drives,
        directory.path(),
        &directory.path().join("storage"),
    );
    assert_eq!(scheduler.missing_drive(&folder).await, None);
    mounted.store(false, Ordering::SeqCst);
    scheduler.resume(files[0].id).await.expect("resume");
    until(&database, files[0].id, DownloadState::RetryWait).await;

    let mut waiting = row(&database, files[0].id).await;
    for look in 0..15 {
        assert_eq!(waiting.state, DownloadState::RetryWait, "look {look}");
        assert_eq!(waiting.retry_count, 0, "look {look} spent a retry");
        let failure = waiting.last_error.as_ref().expect("a reason");
        assert_eq!(failure.code.as_deref(), Some(DRIVE_MISSING_CODE));
        let left = waiting.next_retry_at.expect("a next look") - Timestamp::now();
        assert!(
            left <= SignedDuration::from_mins(5),
            "look {look}: the next one is {left} away"
        );
        waiting = at_its_due_time(&scheduler, &database, &waiting).await;
    }
    let counters = database.retry_counters(files[0].id).await.expect("read");
    assert_eq!(counters.expect("a row").limit_waits, 0);

    mounted.store(true, Ordering::SeqCst);
    at_its_due_time(&scheduler, &database, &waiting).await;
    until(&database, files[0].id, DownloadState::Completed).await;
    assert_intact(&server, &folder.join("release.bin")).await;
}

/// A file that waits for its drive is paused, started by hand and removed like any other.
#[tokio::test]
async fn a_file_that_waits_for_its_drive_is_paused_started_and_removed() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let server = PatternServer::start().await;
    let (files, folder) =
        package(&scheduler, directory.path(), &[server.link("release.bin")]).await;
    let mounted = pretend(
        &scheduler.drives,
        directory.path(),
        &directory.path().join("storage"),
    );
    assert_eq!(scheduler.missing_drive(&folder).await, None);
    mounted.store(false, Ordering::SeqCst);
    let id = files[0].id;
    scheduler.resume(id).await.expect("resume");
    until(&database, id, DownloadState::RetryWait).await;
    attempt_over(&scheduler, &files[0]).await;

    scheduler.pause(id).await.expect("pause");
    assert_eq!(row(&database, id).await.state, DownloadState::Paused);
    scheduler.resume(id).await.expect("start");
    until(&database, id, DownloadState::RetryWait).await;
    attempt_over(&scheduler, &files[0]).await;
    scheduler.resume(id).await.expect("retry now");
    assert_eq!(row(&database, id).await.retry_count, 0);
    until(&database, id, DownloadState::RetryWait).await;
    attempt_over(&scheduler, &files[0]).await;

    scheduler.remove(id).await.expect("remove");
    assert!(database.get_download(id).await.expect("read").is_none());
}

#[test]
fn one_look_at_a_missing_drive_is_enough_for_a_minute() {
    let drives = Drives::default();
    let (root, nas) = (Path::new("/"), Path::new("/mnt/nas"));
    let (one, two) = (nas.join("one"), nas.join("two"));
    let now = Timestamp::now();
    assert_eq!(drives.missing(&on(&one, nas)), None);
    assert!(!drives.is_away(&one, now), "it is there");

    assert_eq!(drives.missing(&on(&one, root)), Some(nas.to_path_buf()));
    drives.not_found(nas, &one, now);
    drives.not_found(nas, &two, now);
    let soon = now + SignedDuration::from_secs(50);
    assert!(drives.is_away(&one, soon) && drives.is_away(&two, soon));
    assert!(!drives.is_away(&nas.join("three"), soon), "never asked");
    let due = now + SignedDuration::from_secs(60);
    assert!(!drives.is_away(&one, due), "the next look is due");

    // One file finds the drive again, and every file on it may start.
    assert_eq!(drives.missing(&on(&one, nas)), None);
    assert!(!drives.is_away(&two, soon));
}

/// Package by package, a package on a missing drive does not hold the one after it, which goes
/// to another drive.
#[tokio::test]
async fn a_package_on_a_missing_drive_does_not_hold_the_next_one() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    scheduler
        .update_runtime_settings(crate::RuntimeSettings {
            max_active_files: 1,
            sequential_packages: true,
            ..crate::RuntimeSettings::default()
        })
        .await
        .expect("settings");
    let server = PatternServer::start().await;
    let (files, folder) =
        package(&scheduler, directory.path(), &[server.link("release.bin")]).await;
    let mounted = pretend(
        &scheduler.drives,
        directory.path(),
        &directory.path().join("storage"),
    );
    assert_eq!(scheduler.missing_drive(&folder).await, None);
    mounted.store(false, Ordering::SeqCst);
    scheduler.resume(files[0].id).await.expect("resume");
    until(&database, files[0].id, DownloadState::RetryWait).await;

    let elsewhere = directory.path().join("elsewhere");
    let (others, folder) = package(&scheduler, &elsewhere, &[server.link("release.bin")]).await;
    scheduler.resume(others[0].id).await.expect("resume");
    until(&database, others[0].id, DownloadState::Completed).await;
    assert_intact(&server, &folder.join("release.bin")).await;
}

/// Points the package of `file` at `to`, as a category change does.
async fn point_at(database: &rd_db::Database, file: &DownloadFile, to: &Path) {
    let to = to.to_string_lossy().into_owned();
    database
        .update_packages(
            vec![file.package_id],
            rd_db::PackageChange {
                category: Some(rd_db::CategoryAssignment {
                    category_id: None,
                    destinations: std::collections::HashMap::from([(file.package_id, to)]),
                }),
                ..Default::default()
            },
        )
        .await
        .expect("category change");
}

/// The move of a package waits for the drive it goes to and nothing of the package runs, so no
/// attempt and no post-processing asks for the move again: the drive coming back has to be
/// enough. The second file keeps the package from ending, whose end would ask as well.
#[tokio::test]
async fn a_package_move_follows_when_its_drive_is_back() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let server = PatternServer::start().await;
    let specs = ["release.bin", "rest.bin"].map(|name| file_spec(name, &server.link(name)));
    let (files, folder) = package_of(&scheduler, directory.path(), specs.into()).await;
    for state in [
        DownloadState::Downloading,
        DownloadState::Verifying,
        DownloadState::Completed,
    ] {
        database
            .transition_download(files[0].id, state)
            .await
            .expect("finish the file");
    }
    std::fs::create_dir_all(&folder).expect("folder");
    std::fs::write(folder.join("release.bin"), b"payload").expect("payload");
    let drive = directory.path().join("drive");
    let to = drive.join("release");
    let mounted = pretend(&scheduler.drives, directory.path(), &drive);
    assert_eq!(scheduler.missing_drive(&to).await, None);

    mounted.store(false, Ordering::SeqCst);
    point_at(&database, &files[0], &to).await;
    let package_id = files[0].package_id;
    scheduler.relocate_package(package_id).await.expect("move");
    assert!(folder.join("release.bin").exists(), "it left its folder");
    assert!(!drive.exists(), "created below the mount point");

    mounted.store(true, Ordering::SeqCst);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while database
        .package_previous_destination(package_id)
        .await
        .expect("read")
        .is_some()
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the move is still waiting although the drive is back"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        std::fs::read(to.join("release.bin")).expect("the moved file"),
        b"payload"
    );
    assert!(!folder.exists(), "the former folder stayed behind");
}

/// The transfer is over and the drive goes while the part file is read for its checksum. That
/// read error is the drive's, not the file's: the file waits, and is loaded when the drive is
/// back, here an empty one.
#[tokio::test]
async fn a_drive_that_goes_during_the_checksum_does_not_fail_the_file() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let server = PatternServer::start().await;
    let (files, folder) =
        package(&scheduler, directory.path(), &[server.link("release.bin")]).await;
    let drive = directory.path().join("storage");
    let mounted = pretend(&scheduler.drives, directory.path(), &drive);
    assert_eq!(scheduler.missing_drive(&folder).await, None);
    let part = half_loaded(&database, &files[0], &folder, &server.payload).await;
    database
        .transition_download(files[0].id, DownloadState::Downloading)
        .await
        .expect("downloading");
    let root = rd_files::StorageRoot::download_destination(&folder)
        .await
        .expect("destination");

    mounted.store(false, Ordering::SeqCst);
    std::fs::remove_dir_all(&drive).expect("the drive's files are gone");
    crate::worker::finish_download(
        &scheduler,
        &files[0],
        &root,
        part.parent().expect("staging"),
        &part,
        folder.join("release.bin"),
    )
    .await
    .expect("recorded");
    let waiting = row(&database, files[0].id).await;
    assert_eq!(
        waiting.state,
        DownloadState::RetryWait,
        "{:?}",
        waiting.last_error
    );
    assert_eq!(waiting.retry_count, 0);
    let failure = waiting.last_error.expect("a reason");
    assert_eq!(failure.code.as_deref(), Some(DRIVE_MISSING_CODE));

    mounted.store(true, Ordering::SeqCst);
    scheduler.resume(files[0].id).await.expect("start");
    until(&database, files[0].id, DownloadState::Completed).await;
    assert_intact(&server, &folder.join("release.bin")).await;
}

/// The same for an attempt that ends with an error nobody gave a code: a folder that cannot be
/// created, a finished file of the last run that cannot be read. A hoster's answer stays one.
#[tokio::test]
async fn only_an_error_of_this_machine_is_put_down_to_the_missing_drive() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let server = PatternServer::start().await;
    let specs = ["local.bin", "remote.bin"].map(|name| file_spec(name, &server.link(name)));
    let (files, folder) = package_of(&scheduler, directory.path(), specs.into()).await;
    let drive = directory.path().join("storage");
    let mounted = pretend(&scheduler.drives, directory.path(), &drive);
    assert_eq!(scheduler.missing_drive(&folder).await, None);
    mounted.store(false, Ordering::SeqCst);
    for (file, failure, wanted) in [
        (
            &files[0],
            Failure::new(crate::common::transient(), "No such file or directory"),
            DownloadState::RetryWait,
        ),
        (
            &files[1],
            Failure::coded(rd_core::FailureKind::Permanent, "http.status", "gone"),
            DownloadState::Failed,
        ),
    ] {
        database
            .transition_download(file.id, DownloadState::Downloading)
            .await
            .expect("downloading");
        crate::failures::record_error(&scheduler, file, failure)
            .await
            .expect("recorded");
        assert_eq!(row(&database, file.id).await.state, wanted);
    }
}
