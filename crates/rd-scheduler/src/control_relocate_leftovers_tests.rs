//! RD-1640-06 — what lies in a package's folder and is no file of its rows: whose it is, and
//! that it follows its package after a failure.

use std::{path::Path, time::Duration};

use rd_core::{DownloadFile, DownloadState, PackageState};

use crate::{
    SchedulerHandle,
    pattern_server::{file_spec, package_of, scheduler},
};

/// A package below `base` whose one file, `name`, finished. Two calls with one `base` give two
/// packages in one folder.
pub(super) async fn finished(
    scheduler: &SchedulerHandle,
    base: &Path,
    name: &str,
) -> (DownloadFile, std::path::PathBuf) {
    let link = format!("http://127.0.0.1:9/{name}").parse().expect("url");
    let (files, folder) = package_of(scheduler, base, vec![file_spec(name, &link)]).await;
    let file = files.into_iter().next().expect("one file");
    for state in [
        DownloadState::Downloading,
        DownloadState::Verifying,
        DownloadState::Completed,
    ] {
        scheduler
            .database
            .transition_download(file.id, state)
            .await
            .expect("finish the file");
    }
    scheduler
        .database
        .set_package_state(file.package_id, PackageState::Completed, None, None, None)
        .await
        .expect("package state");
    std::fs::create_dir_all(&folder).expect("folder");
    std::fs::write(folder.join(name), name).expect("payload");
    (file, folder)
}

/// Points the package of `file` at `to`, as a category change does.
pub(super) async fn point_at(scheduler: &SchedulerHandle, file: &DownloadFile, to: &Path) {
    scheduler
        .database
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

/// Two packages of one folder get new categories together. No row names the folder any more
/// when the first one moves, but the second one's file is still in it.
#[tokio::test]
async fn a_move_leaves_the_files_another_move_is_still_to_fetch() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, _database) = scheduler(directory.path()).await;
    // The moves run when this test asks for them, and not at the end of a package.
    scheduler.shutdown.cancel();
    tokio::task::yield_now().await;
    let (first, folder) = finished(&scheduler, directory.path(), "first.bin").await;
    let (second, shared) = finished(&scheduler, directory.path(), "second.bin").await;
    assert_eq!(shared, folder);
    assert_ne!(first.package_id, second.package_id);
    std::fs::write(folder.join("notes.txt"), "unpacked").expect("leftover");
    let (films, series) = (
        directory.path().join("films"),
        directory.path().join("series"),
    );
    point_at(&scheduler, &first, &films).await;
    point_at(&scheduler, &second, &series).await;

    scheduler
        .relocate_package(first.package_id)
        .await
        .expect("the first move");
    assert!(films.join("first.bin").exists());
    assert!(
        folder.join("second.bin").exists() && !films.join("second.bin").exists(),
        "another package's file was taken along"
    );

    scheduler
        .relocate_package(second.package_id)
        .await
        .expect("the second move");
    assert!(series.join("second.bin").exists());
    assert!(series.join("notes.txt").exists(), "nobody took the rest");
    assert!(!folder.exists(), "the former folder stayed behind");
}

/// The row's own file has nothing to carry, and what was unpacked beside it cannot be: the move
/// stays on record and is tried again by itself.
#[tokio::test]
async fn unpacked_leftovers_that_failed_follow_by_themselves() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let (file, folder) = finished(&scheduler, directory.path(), "release.rar").await;
    // The cleanup after the unpack.
    std::fs::remove_file(folder.join("release.rar")).expect("archive");
    std::fs::create_dir(folder.join("Extras")).expect("folder");
    std::fs::write(folder.join("Extras").join("film.mkv"), "film").expect("unpacked");
    // Nothing can be created below a file.
    let drive = directory.path().join("drive");
    std::fs::write(&drive, b"").expect("the broken drive");
    let to = drive.join("release");
    point_at(&scheduler, &file, &to).await;
    scheduler
        .relocate_package(file.package_id)
        .await
        .expect("the pass itself");
    let recorded = async || {
        database
            .package_previous_destination(file.package_id)
            .await
            .expect("read")
            .is_some()
    };
    assert!(recorded().await, "the leftovers were given up");
    assert!(folder.join("Extras").join("film.mkv").exists());

    std::fs::remove_file(&drive).expect("the drive works again");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while recorded().await {
        assert!(
            tokio::time::Instant::now() < deadline,
            "nobody asked for the move again"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let moved = std::fs::read_to_string(to.join("Extras").join("film.mkv"));
    assert_eq!(moved.expect("the moved file"), "film");
    assert!(!folder.exists());
}

/// The folder `real` below `directory`, and a link to it.
#[cfg(unix)]
fn two_ways(directory: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let (real, link) = (directory.join("real"), directory.join("link"));
    std::fs::create_dir(&real).expect("folder");
    std::os::unix::fs::symlink(&real, &link).expect("link");
    (real, link)
}

/// RD-1650-04: two packages of one folder, and the second names it through a link.
#[cfg(unix)]
#[tokio::test]
async fn a_move_leaves_the_files_of_a_package_that_names_the_folder_differently() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, _database) = scheduler(directory.path()).await;
    let (real, link) = two_ways(directory.path());
    let (first, folder) = finished(&scheduler, &real, "first.bin").await;
    finished(&scheduler, &link, "second.bin").await;
    std::fs::write(folder.join("second.nfo"), "about the second").expect("another file");
    let films = directory.path().join("films");
    point_at(&scheduler, &first, &films).await;

    scheduler
        .relocate_package(first.package_id)
        .await
        .expect("the move");

    assert!(films.join("first.bin").exists());
    assert!(!folder.join("first.bin").exists());
    for file in ["second.bin", "second.nfo"] {
        assert!(folder.join(file).exists(), "{file} was taken along");
    }
}

/// RD-1650-04: a package folder that is a link to the download folder holds everybody's files.
#[cfg(unix)]
#[tokio::test]
async fn a_move_out_of_the_download_folder_takes_only_the_file_of_the_row() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, _database) = scheduler(directory.path()).await;
    let downloads = scheduler.config.downloads_directory.clone();
    std::fs::create_dir_all(&downloads).expect("download folder");
    let way = directory.path().join("way");
    std::os::unix::fs::symlink(&downloads, &way).expect("link");
    let (file, _) = finished(&scheduler, directory.path(), "own.bin").await;
    point_at(&scheduler, &file, &way).await;
    scheduler
        .relocate_package(file.package_id)
        .await
        .expect("into the download folder");
    assert!(downloads.join("own.bin").exists());
    std::fs::write(downloads.join("mine.txt"), "a person's").expect("another file");
    let films = directory.path().join("films");
    point_at(&scheduler, &file, &films).await;

    scheduler
        .relocate_package(file.package_id)
        .await
        .expect("and out of it");

    assert!(films.join("own.bin").exists());
    assert!(downloads.join("mine.txt").exists(), "taken along");
}

/// RD-1650-04: a package whose folder is around this one keeps what it has inside it; without
/// anything there it does not hold the rest back.
#[tokio::test]
async fn a_package_around_the_folder_counts_only_with_a_file_inside() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, _database) = scheduler(directory.path()).await;
    let (first, folder) = finished(&scheduler, directory.path(), "first.bin").await;
    std::fs::write(folder.join("notes.txt"), "unpacked").expect("leftover");
    let (around, _) = finished(&scheduler, &directory.path().join("else"), "around.bin").await;
    let storage = folder.parent().expect("the folder around").to_path_buf();
    point_at(&scheduler, &around, &storage).await;
    scheduler
        .relocate_package(around.package_id)
        .await
        .expect("the package around");
    let films = directory.path().join("films");
    point_at(&scheduler, &first, &films).await;

    scheduler
        .relocate_package(first.package_id)
        .await
        .expect("the move");

    assert!(films.join("notes.txt").exists(), "nobody took the rest");
    assert!(storage.join("around.bin").exists());
}
