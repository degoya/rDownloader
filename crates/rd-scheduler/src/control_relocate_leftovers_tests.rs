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
async fn finished(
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
async fn point_at(scheduler: &SchedulerHandle, file: &DownloadFile, to: &Path) {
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
