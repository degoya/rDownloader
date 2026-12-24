//! RD-1650-04: a file that was in the folder before the unpack and was only replaced by it is not
//! recorded as unpacked, so a package reset leaves it; the package's own earlier output is.

use std::path::Path;

use rd_core::{DownloadState, PackageId, PostprocessKind};
use rd_db::Database;
use serde_json::{Value, json};

use crate::{
    tests::run_extraction,
    unpack_same_names_tests::{names_in, read, unpack_codes, zip_of},
    unpack_subfolder_tests::{database_with, seed_archives, unpack_again},
};

fn archive() -> Vec<u8> {
    zip_of(&[("film.txt", b"film"), ("info.txt", b"info")])
}

/// A package with `own.zip`, unpacked over the `info.txt` a person had in the folder.
async fn unpacked_over_a_file(temp: &Path) -> (Database, PackageId, std::path::PathBuf) {
    let database = database_with(temp, json!({})).await;
    let folder = temp.join("dl");
    std::fs::create_dir_all(&folder).expect("folder");
    std::fs::write(folder.join("info.txt"), b"a person's").expect("file");
    let package = seed_archives(&database, &folder, None, &[("own.zip", archive())]).await;
    run_extraction(&database, temp, package).await;
    assert_eq!(read(&folder.join("info.txt")), "info");
    (database, package, folder)
}

/// What a package reset would delete.
async fn recorded(database: &Database, package: PackageId) -> Vec<String> {
    database
        .package_reset_plan(package)
        .await
        .expect("plan")
        .unpack_outputs
}

/// The files the unpack step says it replaced.
async fn replaced(database: &Database, package: PackageId) -> Value {
    let steps = database
        .list_postprocess_steps(&package.to_string())
        .await
        .expect("steps");
    let record = steps
        .into_iter()
        .find(|step| step.kind == PostprocessKind::ExtractZip)
        .and_then(|step| step.checkpoint)
        .expect("a record");
    serde_json::from_slice::<Value>(&record).expect("JSON")["replaced"].clone()
}

#[tokio::test]
async fn a_file_the_unpack_only_replaced_is_not_recorded_also_after_a_rerun() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (database, package, folder) = unpacked_over_a_file(temp.path()).await;
    let film = [folder.join("film.txt").to_string_lossy().into_owned()];
    assert_eq!(recorded(&database, package).await, film);
    assert_eq!(replaced(&database, package).await, json!(["info.txt"]));

    // Now `film.txt` is there as well, and it is the package's own.
    unpack_again(&database, temp.path(), package).await;

    assert_eq!(recorded(&database, package).await, film);
    assert_eq!(replaced(&database, package).await, json!(["info.txt"]));
}

/// The kept file is in the folder when the package is loaded and unpacked again: no second copy,
/// no failure, and it still is not the package's.
#[tokio::test]
async fn an_unpack_after_a_reset_meets_the_file_that_stayed() {
    for kept in ["info", "changed by the person"] {
        let temp = tempfile::tempdir().expect("tempdir");
        let (database, package, folder) = unpacked_over_a_file(temp.path()).await;
        for path in recorded(&database, package).await {
            std::fs::remove_file(path).expect("what the reset deletes");
        }
        std::fs::write(folder.join("info.txt"), kept).expect("the file that stayed");
        let files = database.reset_package(package, true).await.expect("reset");
        for state in [
            DownloadState::Resolving,
            DownloadState::Downloading,
            DownloadState::Verifying,
            DownloadState::Completed,
        ] {
            database
                .transition_download(files[0].id, state)
                .await
                .expect("transition");
        }

        run_extraction(&database, temp.path(), package).await;

        assert_eq!(names_in(&folder), ["film.txt", "info.txt", "own.zip"]);
        assert_eq!(read(&folder.join("info.txt")), "info");
        assert_eq!(
            unpack_codes(&database, package).await,
            [("postprocess.unpack_completed".to_owned(), None)]
        );
        assert_eq!(
            recorded(&database, package).await,
            [folder.join("film.txt").to_string_lossy().into_owned()]
        );
    }
}
