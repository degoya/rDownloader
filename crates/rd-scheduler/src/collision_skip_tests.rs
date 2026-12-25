//! RD-1670-03 — a file the rule "skip" leaves out leaves no empty staging folder behind.

use std::{ops::ControlFlow, path::Path};

use rd_core::{CollisionPolicy, DownloadState};

use crate::{
    collision::{after_transfer, before_transfer},
    pattern_server::{file_spec, package_of},
};

/// Skips one file, before its transfer or after it, with or without a part file of another one in
/// the staging folder, and answers whether that folder is still there.
async fn folder_stays(directory: &Path, fetched: bool, another: bool) -> bool {
    let database = rd_db::Database::open(directory.join("skip.sqlite3"))
        .await
        .expect("database");
    // Admits nothing: the test takes the worker's steps itself.
    let scheduler = crate::common::start(directory, &database, 0).await;
    let link: url::Url = "https://example.invalid/file.bin".parse().expect("url");
    let specs = vec![file_spec("file.bin", &link)];
    let (files, folder) = package_of(&scheduler, directory, specs).await;
    let id = files[0].id;
    database
        .set_package_collision_policy(files[0].package_id, Some(CollisionPolicy::Skip))
        .await
        .expect("policy");
    let staging = folder.join(".rdownloader");
    std::fs::create_dir_all(&staging).expect("staging");
    std::fs::write(folder.join("file.bin"), b"existing").expect("existing file");
    let part = staging.join(format!("{id}.part"));
    let others = staging.join("another.part");
    if another {
        std::fs::write(&others, b"half").expect("another part");
    }
    database
        .transition_download(id, DownloadState::Downloading)
        .await
        .expect("transition");

    let skipped = if fetched {
        std::fs::write(&part, b"fetched").expect("part");
        database
            .transition_download(id, DownloadState::Verifying)
            .await
            .expect("transition");
        let file = crate::common::row(&database, id).await;
        after_transfer(&scheduler, &file, &part, folder.join("file.bin"), None)
            .await
            .expect("decision")
            .is_break()
    } else {
        let file = crate::common::row(&database, id).await;
        let flow = before_transfer(&scheduler, &file, &folder, &part, None)
            .await
            .expect("decision");
        matches!(flow, ControlFlow::Break(()))
    };

    assert!(skipped, "the rule did not end the attempt");
    let row = crate::common::row(&database, id).await;
    assert_eq!(row.state, DownloadState::Failed);
    assert!(!part.exists(), "the part file stayed");
    assert_eq!(others.exists(), another, "another file's part");
    staging.exists()
}

#[tokio::test]
async fn a_skipped_file_leaves_no_empty_staging_folder() {
    for fetched in [false, true] {
        let directory = tempfile::tempdir().expect("temp");
        assert!(
            !folder_stays(directory.path(), fetched, false).await,
            "fetched: {fetched}"
        );
    }
}

#[tokio::test]
async fn a_skipped_file_leaves_the_part_of_another_one() {
    for fetched in [false, true] {
        let directory = tempfile::tempdir().expect("temp");
        assert!(
            folder_stays(directory.path(), fetched, true).await,
            "fetched: {fetched}"
        );
    }
}
