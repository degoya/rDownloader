//! `scheduler.after_package_file_moved` (RD-1580-20): a move stops with one file in the new
//! folder and the rest in the old one, and the category changes again before the next pass. The
//! files already moved lie in a folder neither side of the package's row names.

use std::path::{Path, PathBuf};

use rd_core::{DownloadFile, failpoint::FailpointGuard};
use rd_scheduler::SchedulerHandle;

use super::{finished, paused_package};

/// The finished package in `old`: its payload, and a file no download row knows.
async fn package_in(root: &Path) -> (SchedulerHandle, rd_db::Database, DownloadFile, PathBuf) {
    let (scheduler, database, file, old) = paused_package(root).await;
    finished::with_payload(&database, &file, &old).await;
    tokio::fs::write(old.join("notes.txt"), b"mine")
        .await
        .expect("extra file");
    (scheduler, database, file, old)
}

/// A category change to `folder`, as the endpoint writes it.
async fn point_at(database: &rd_db::Database, file: &DownloadFile, folder: &Path) {
    database
        .update_packages(
            vec![file.package_id],
            rd_db::PackageChange {
                category: Some(rd_db::CategoryAssignment {
                    category_id: None,
                    destinations: std::collections::HashMap::from([(
                        file.package_id,
                        folder.to_string_lossy().into_owned(),
                    )]),
                }),
                ..Default::default()
            },
        )
        .await
        .expect("category change");
}

/// Runs the move and stops it once its first file arrived.
async fn stopped_move(scheduler: &SchedulerHandle, file: &DownloadFile) {
    let guard = FailpointGuard::once("scheduler.after_package_file_moved");
    assert!(
        scheduler.relocate_package(file.package_id).await.is_err(),
        "the crash point did not stop the move"
    );
    assert!(guard.fired(), "the crash point was never reached");
}

/// The next pass: everything is in `folder`, once, no other folder is left, nothing is recorded.
async fn assert_ends_in(
    scheduler: &SchedulerHandle,
    database: &rd_db::Database,
    file: &DownloadFile,
    folder: &Path,
    left: &[&Path],
) {
    scheduler
        .relocate_package(file.package_id)
        .await
        .expect("the resumed move");
    let mut names = Vec::new();
    let mut entries = tokio::fs::read_dir(folder).await.expect("the new folder");
    while let Some(entry) = entries.next_entry().await.expect("entry") {
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    let mut expected = [file.file_name.clone(), "notes.txt".to_owned()];
    expected.sort();
    assert_eq!(names, expected);
    assert_eq!(
        tokio::fs::read(folder.join(&file.file_name))
            .await
            .expect("payload"),
        b"payload"
    );
    for former in left {
        assert!(!former.exists(), "{} was left behind", former.display());
    }
    let outstanding = database
        .package_previous_destination(file.package_id)
        .await
        .expect("previous destination");
    assert_eq!(outstanding, None, "the move is still recorded");
    let targets = database
        .package_move_targets(file.package_id)
        .await
        .expect("targets");
    assert!(targets.is_empty(), "still recorded: {targets:?}");
}

#[tokio::test]
async fn a_category_changed_after_a_stopped_move_collects_from_both_folders() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, database, file, old) = package_in(temporary.path()).await;
    let first = temporary.path().join("films").join("Example Package");
    let second = temporary.path().join("series").join("Example Package");

    point_at(&database, &file, &first).await;
    stopped_move(&scheduler, &file).await;
    assert!(first.join(&file.file_name).exists(), "the file had moved");
    assert!(old.join("notes.txt").exists(), "the rest had not");

    point_at(&database, &file, &second).await;
    assert_ends_in(&scheduler, &database, &file, &second, &[&old, &first]).await;
}

#[tokio::test]
async fn a_category_changed_back_after_a_stopped_move_brings_the_moved_file_back() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, database, file, old) = package_in(temporary.path()).await;
    let first = temporary.path().join("films").join("Example Package");

    point_at(&database, &file, &first).await;
    stopped_move(&scheduler, &file).await;
    point_at(&database, &file, &old).await;
    assert_ends_in(&scheduler, &database, &file, &old, &[&first]).await;
}

#[tokio::test]
async fn two_stopped_moves_in_a_row_lose_neither_folder() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, database, file, old) = package_in(temporary.path()).await;
    let folder = |category: &str| temporary.path().join(category).join("Example Package");
    let (first, second, third) = (folder("films"), folder("series"), folder("music"));

    point_at(&database, &file, &first).await;
    stopped_move(&scheduler, &file).await;
    point_at(&database, &file, &second).await;
    stopped_move(&scheduler, &file).await;
    point_at(&database, &file, &third).await;
    assert_ends_in(
        &scheduler,
        &database,
        &file,
        &third,
        &[&old, &first, &second],
    )
    .await;
}

/// Across devices a move copies before it removes: a stop in between leaves the file in both
/// folders, and the package must not end with two of them.
#[tokio::test]
async fn a_copy_a_stopped_move_left_does_not_become_a_second_file() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, database, file, old) = package_in(temporary.path()).await;
    let first = temporary.path().join("films").join("Example Package");
    let second = temporary.path().join("series").join("Example Package");

    point_at(&database, &file, &first).await;
    stopped_move(&scheduler, &file).await;
    tokio::fs::copy(first.join(&file.file_name), old.join(&file.file_name))
        .await
        .expect("the original, not removed yet");
    point_at(&database, &file, &second).await;
    assert_ends_in(&scheduler, &database, &file, &second, &[&old, &first]).await;
}
