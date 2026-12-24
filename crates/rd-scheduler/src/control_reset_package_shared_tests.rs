//! RD-1650-04 — "Reset the package completely" deletes the files that provably came out of the
//! package's archives, one by one, and a folder only once it is empty.

use std::path::Path;

use rd_core::{DownloadFile, DownloadId, DownloadState, PackageId};

use super::tests::{complete, failed_package};
use crate::SchedulerHandle;

/// Resets the package and answers the folders that stay.
async fn reset(scheduler: &SchedulerHandle, package: PackageId) -> Vec<String> {
    let reset = scheduler
        .reset_package(package, true)
        .await
        .expect("the reset");
    let rows = scheduler
        .database
        .downloads_for_package(package)
        .await
        .expect("rows");
    assert!(rows.iter().all(|row| row.state == DownloadState::Queued));
    reset.kept_folders
}

/// A package that names the folder `way` and finished `file_name` there.
async fn finished_beside(scheduler: &SchedulerHandle, way: &Path, file_name: &str) -> DownloadFile {
    let package_id = PackageId::new();
    scheduler
        .database
        .create_package(rd_db::NewPackage {
            id: package_id,
            name: "other".to_owned(),
            destination: way.to_string_lossy().into_owned(),
            category_id: None,
            priority: Some(rd_core::DownloadPriority::Normal),
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        })
        .await
        .expect("package");
    let file = scheduler
        .database
        .create_download(rd_db::NewDownload {
            id: DownloadId::new(),
            package_id,
            source: "https://example.invalid/other".parse().expect("url"),
            file_name: file_name.to_owned(),
            total_bytes: None,
            expected_checksum: None,
            account_id: None,
            proxy_profile_id: None,
            auth_profile: rd_core::AuthProfileSelection::Auto,
            initial_state: DownloadState::Paused,
            kind: rd_core::DownloadKind::Http,
            media: None,
            remote_credential_id: None,
            replay: None,
            mirror_group: None,
            enrichment: Vec::new(),
            secret_fragment: None,
        })
        .await
        .expect("download");
    complete(scheduler, &file).await;
    file
}

#[tokio::test]
async fn a_file_put_into_an_unpacked_folder_later_survives_the_reset() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, files, folder) = failed_package(temporary.path()).await;
    let extras = folder.join("Extras");
    std::fs::write(extras.join("mine.txt"), b"mine").expect("a person's file");

    let kept = reset(&scheduler, files[0].package_id).await;

    assert_eq!(kept, ["Extras"]);
    assert!(!extras.join("extra.txt").exists(), "the unpacked file");
    assert!(!folder.join("film.mkv").exists(), "the unpacked file");
    assert_eq!(
        std::fs::read(extras.join("mine.txt")).expect("the person's file"),
        b"mine"
    );
}

/// What a version before this one recorded: the folder, and nothing about what is in it.
#[tokio::test]
async fn a_record_that_names_only_a_folder_deletes_no_file_in_it() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, files, folder) = failed_package(temporary.path()).await;
    let package = files[0].package_id;
    let (old, empty) = (folder.join("Old"), folder.join("Empty"));
    for folder in [&old, &empty] {
        std::fs::create_dir(folder).expect("folder");
    }
    std::fs::write(old.join("film.mkv"), b"unpacked or not").expect("file");
    scheduler
        .database
        .record_package_outputs(
            package,
            [&old, &empty]
                .map(|folder| folder.to_string_lossy().into_owned())
                .to_vec(),
        )
        .await
        .expect("an old record");

    let kept = reset(&scheduler, package).await;

    assert_eq!(kept, ["Old"]);
    assert!(old.join("film.mkv").exists(), "nothing proves whose it is");
    assert!(!empty.exists(), "an empty folder goes");
    assert!(!folder.join("film.mkv").exists(), "the unpacked file");
}

#[tokio::test]
async fn a_file_that_is_another_packages_by_now_stays() {
    for way in ["storage/Broken Set", "way"] {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let (scheduler, files, folder) = failed_package(temporary.path()).await;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&folder, temporary.path().join("way")).expect("link");
        let way = temporary.path().join(way);
        if !way.exists() {
            continue;
        }
        // The other package replaced it, as the rule "overwrite" lets it.
        finished_beside(&scheduler, &way, "film.mkv").await;
        std::fs::write(folder.join("film.mkv"), b"the other film").expect("payload");

        reset(&scheduler, files[0].package_id).await;

        assert!(folder.join("film.mkv").exists(), "{}", way.display());
        assert!(!folder.join("Extras").exists(), "the unpacked folder");
    }
}

/// With the rule "compare" two packages can have one file; neither reset takes it from the other.
#[tokio::test]
async fn a_download_two_packages_have_stays_for_the_other_one() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, files, folder) = failed_package(temporary.path()).await;
    finished_beside(&scheduler, &folder, "set.part2.rar").await;

    reset(&scheduler, files[0].package_id).await;

    assert!(folder.join("set.part2.rar").exists());
}

/// A link that has taken the place of an unpacked folder leads to files the unpack never made.
#[cfg(unix)]
#[tokio::test]
async fn nothing_is_deleted_through_a_link_out_of_the_folder() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, files, folder) = failed_package(temporary.path()).await;
    let elsewhere = temporary.path().join("elsewhere");
    std::fs::rename(folder.join("Extras"), &elsewhere).expect("moved away");
    std::os::unix::fs::symlink(&elsewhere, folder.join("Extras")).expect("link");

    reset(&scheduler, files[0].package_id).await;

    assert!(elsewhere.join("extra.txt").exists());
}
