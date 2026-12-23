//! The moves of packages between drives that come and go: they follow by themselves.

use super::*;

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

/// A file could not be moved and no drive is known to be missing: a share that answers with
/// errors, or a drive on Windows, where a missing one is not noticed. Nothing of the package
/// runs, so nobody asks for the move again once the drive works (RD-1640-06).
#[tokio::test]
async fn a_package_move_with_a_failed_file_goes_on_by_itself() {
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
    // Nothing can be created below a file.
    let drive = directory.path().join("drive");
    std::fs::write(&drive, b"").expect("the broken drive");
    let to = drive.join("release");
    point_at(&database, &files[0], &to).await;
    let package_id = files[0].package_id;
    scheduler.relocate_package(package_id).await.expect("move");
    assert!(folder.join("release.bin").exists(), "it left its folder");

    std::fs::remove_file(&drive).expect("the drive works again");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while database
        .package_previous_destination(package_id)
        .await
        .expect("read")
        .is_some()
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "nobody asked for the move again"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        std::fs::read(to.join("release.bin")).expect("the moved file"),
        b"payload"
    );
}
