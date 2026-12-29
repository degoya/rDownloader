//! The removal of a finished package that stops nothing (RD-1730-05): what stays on disk, what
//! keeps the package, and that a retry which has no due time yet counts as one.

use std::{path::Path, sync::atomic::Ordering};

use rd_core::{DownloadFile, DownloadState, Failure, FailureKind, PackageState};
use rd_db::{FinishedPackage, PackageHold};

use super::tests::paused_package;
use crate::SchedulerHandle;

/// Completes the package by hand, as the pipeline does once it is through.
async fn completed(scheduler: &SchedulerHandle, file: &DownloadFile) -> FinishedPackage {
    let database = &scheduler.database;
    database
        .set_package_state(file.package_id, PackageState::Completed, None, None, None)
        .await
        .expect("complete the package");
    let row = database
        .get_package(file.package_id)
        .await
        .expect("read")
        .expect("package row");
    FinishedPackage {
        id: row.id,
        completed_at: row.completed_at.expect("the time it finished"),
        keep_failed: false,
    }
}

async fn remove(scheduler: &SchedulerHandle, package: FinishedPackage) -> Option<PackageHold> {
    scheduler
        .remove_finished_package(
            package.id,
            scheduler.database.remove_finished_package(package),
        )
        .await
        .expect("answer")
}

async fn folder(scheduler: &SchedulerHandle, file: &DownloadFile) -> std::path::PathBuf {
    let row = scheduler
        .database
        .get_package(file.package_id)
        .await
        .expect("read")
        .expect("package row");
    let folder = Path::new(&row.destination).to_owned();
    std::fs::create_dir_all(&folder).expect("folder");
    folder
}

async fn finish(scheduler: &SchedulerHandle, file: &DownloadFile) {
    for state in [DownloadState::Downloading, DownloadState::Verifying] {
        scheduler
            .database
            .transition_download(file.id, state)
            .await
            .expect("on its way");
    }
    scheduler
        .database
        .complete_download(file.id, file.file_name.clone(), None)
        .await
        .expect("complete");
}

#[tokio::test]
async fn the_files_of_a_removed_package_stay_on_disk() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, _destination) = paused_package(temporary.path()).await;
    let folder = folder(&scheduler, &file).await;
    std::fs::write(folder.join(&file.file_name), b"payload").expect("payload");
    std::fs::write(folder.join("unpacked.mkv"), b"unpacked").expect("unpacked");
    finish(&scheduler, &file).await;
    let package = completed(&scheduler, &file).await;

    assert_eq!(remove(&scheduler, package).await, None);

    assert!(
        scheduler
            .database
            .get_package(package.id)
            .await
            .expect("lookup")
            .is_none()
    );
    assert_eq!(
        std::fs::read(folder.join(&file.file_name)).expect("payload"),
        b"payload"
    );
    assert!(folder.join("unpacked.mkv").is_file());
    assert!(
        !scheduler.active.lock().await.held.contains_key(&file.id),
        "the hold went with the removal"
    );
}

/// A paused file is neither cancelled nor removed, and it can be resumed afterwards.
#[tokio::test]
async fn a_package_that_stays_is_left_as_it_was() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, _destination) = paused_package(temporary.path()).await;
    let package = completed(&scheduler, &file).await;

    assert_eq!(remove(&scheduler, package).await, Some(PackageHold::Files));

    let row = scheduler
        .database
        .get_download(file.id)
        .await
        .expect("lookup")
        .expect("the file is still there");
    assert_eq!(row.state, DownloadState::Paused);
    assert!(!scheduler.active.lock().await.held.contains_key(&file.id));
}

/// The scheduler writes the due time of a retry up to a minute after the failure.
#[tokio::test]
async fn a_failure_the_automatic_retry_takes_up_is_waited_for_before_it_has_a_time() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, _destination) = paused_package(temporary.path()).await;
    let awaits = async |failure: FailureKind, enabled: bool| {
        scheduler
            .auto_retry_failed
            .store(enabled, Ordering::Release);
        scheduler
            .database
            .record_failure(file.id, Failure::new(failure, "no luck"), None)
            .await
            .expect("record the failure");
        scheduler
            .awaits_auto_retry(file.package_id)
            .await
            .expect("answer")
    };

    assert!(awaits(FailureKind::Offline, true).await);
    assert!(!awaits(FailureKind::Offline, false).await, "switched off");
    assert!(
        !awaits(FailureKind::Permanent, true).await,
        "never tried again"
    );
}
