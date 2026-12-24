//! RD-1650-04: a package's pipeline in a folder another package has as well. What the other one
//! downloaded or unpacked stays, whichever way its row names the folder, and so does what a person
//! put beside it.

use std::path::{Path, PathBuf};

use rd_core::PackageId;
use rd_db::Database;
use serde_json::json;

use crate::{
    sort_job_tests::{prepared, sorted_package},
    tests::{run_extraction, seed_completed_file, zip_bytes},
    unpack_same_names_tests::{names_in, read, zip_of},
    unpack_subfolder_tests::{database_with, seed_archives},
    upload_shared_tests::{add_package, write},
};

/// The ways a second package can name the folder `dl` below `temp`: as the first one does and,
/// where links are to be had, through a link.
fn ways(temp: &Path) -> Vec<PathBuf> {
    let folder = temp.join("dl");
    #[cfg(unix)]
    {
        let link = temp.join("way");
        std::os::unix::fs::symlink(&folder, &link).expect("link");
        vec![folder, link]
    }
    #[cfg(not(unix))]
    vec![folder]
}

/// Another package that names the folder `way` and downloaded `files` there.
async fn neighbour(database: &Database, way: &Path, files: &[&str]) -> PackageId {
    write(way, files);
    let package = add_package(database, "other", way).await;
    for file in files {
        seed_completed_file(database, package, file).await;
    }
    package
}

#[tokio::test]
async fn the_cleanup_leaves_the_files_of_the_other_package() {
    for way in 0..2 {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = database_with(
            temp.path(),
            json!({ "cleanup_extensions": ["nfo", "sfv"], "sfv_verify": false }),
        )
        .await;
        let folder = temp.path().join("dl");
        let archive = zip_of(&[("film.mkv", b"film"), ("film.nfo", b"about the film")]);
        let package = seed_archives(&database, &folder, None, &[("own.zip", archive)]).await;
        let ways = ways(temp.path());
        let Some(way) = ways.get(way) else { continue };
        neighbour(&database, way, &["other.nfo", "other.sfv"]).await;
        write(&folder, &["mine.nfo"]);

        run_extraction(&database, temp.path(), package).await;

        assert_eq!(
            names_in(&folder),
            ["film.mkv", "mine.nfo", "other.nfo", "other.sfv", "own.zip"],
            "{}",
            way.display()
        );
    }
}

/// Also for a package that is alone in its folder.
#[tokio::test]
async fn the_cleanup_does_not_look_into_the_folder_of_running_transfers() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), json!({ "cleanup_extensions": ["nfo"] })).await;
    let folder = temp.path().join("dl");
    let archive = zip_of(&[("film.mkv", b"film"), ("film.nfo", b"about the film")]);
    let package = seed_archives(&database, &folder, None, &[("own.zip", archive)]).await;
    write(
        &folder,
        &[".rdownloader/0199.nfo", ".rdownloader-0199/1.nfo"],
    );

    run_extraction(&database, temp.path(), package).await;

    assert!(!folder.join("film.nfo").exists());
    assert!(folder.join(".rdownloader/0199.nfo").is_file());
    assert!(folder.join(".rdownloader-0199/1.nfo").is_file());
}

#[tokio::test]
async fn recursive_unpacking_opens_only_what_the_package_unpacked() {
    for way in 0..2 {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = database_with(temp.path(), json!({ "recursive_unpack": true })).await;
        let folder = temp.path().join("dl");
        let inner = zip_bytes("payload.txt", b"payload");
        let outer = zip_bytes("inner.zip", &inner);
        let package = seed_archives(&database, &folder, None, &[("outer.zip", outer)]).await;
        let ways = ways(temp.path());
        let Some(way) = ways.get(way) else { continue };
        neighbour(&database, way, &["other.zip"]).await;
        let other = zip_bytes("other.txt", b"other");
        std::fs::write(way.join("other.zip"), &other).expect("the other package's archive");

        run_extraction(&database, temp.path(), package).await;

        assert_eq!(
            names_in(&folder),
            ["other.zip", "outer.zip", "payload.txt"],
            "{}",
            way.display()
        );
    }
}

#[tokio::test]
async fn recursive_unpacking_leaves_an_archive_a_person_put_there() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), json!({ "recursive_unpack": true })).await;
    let folder = temp.path().join("dl");
    let inner = zip_bytes("payload.txt", b"payload");
    let outer = zip_bytes("CD1/inner.zip", &inner);
    let package = seed_archives(&database, &folder, None, &[("outer.zip", outer)]).await;
    std::fs::write(folder.join("mine.zip"), zip_bytes("mine.txt", b"mine")).expect("archive");

    run_extraction(&database, temp.path(), package).await;

    assert_eq!(names_in(&folder), ["CD1", "mine.zip", "outer.zip"]);
    // The inner archive is unpacked beside itself (RD-1650-06).
    assert_eq!(names_in(&folder.join("CD1")), ["payload.txt"]);
}

#[tokio::test]
async fn unpacked_content_replaces_no_file_of_the_other_package() {
    for way in 0..2 {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = database_with(temp.path(), json!({})).await;
        let folder = temp.path().join("dl");
        let archive = zip_of(&[("info.txt", b"own"), ("film.txt", b"own")]);
        let package = seed_archives(&database, &folder, None, &[("own.zip", archive)]).await;
        let ways = ways(temp.path());
        let Some(way) = ways.get(way) else { continue };
        let archive = zip_bytes("film.txt", b"unpacked by the other");
        let other = seed_archives(&database, way, None, &[("other.zip", archive)]).await;
        run_extraction(&database, temp.path(), other).await;
        write(way, &["info.txt"]);
        seed_completed_file(&database, other, "info.txt").await;

        run_extraction(&database, temp.path(), package).await;

        assert_eq!(read(&folder.join("info.txt")), "info.txt");
        assert_eq!(read(&folder.join("info (1).txt")), "own");
        assert_eq!(read(&folder.join("film.txt")), "unpacked by the other");
        assert_eq!(read(&folder.join("film (1).txt")), "own");
    }
}

/// Also when the other package's unpack only replaced a file that was there before it.
#[tokio::test]
async fn a_file_the_other_package_replaced_is_not_replaced_again() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), json!({})).await;
    let folder = temp.path().join("dl");
    write(&folder, &["film.txt"]);
    let archive = zip_bytes("film.txt", b"unpacked by the other");
    let other = seed_archives(&database, &folder, None, &[("other.zip", archive)]).await;
    run_extraction(&database, temp.path(), other).await;
    let archive = zip_bytes("film.txt", b"own");
    let package = seed_archives(&database, &folder, None, &[("own.zip", archive)]).await;

    run_extraction(&database, temp.path(), package).await;

    assert_eq!(read(&folder.join("film.txt")), "unpacked by the other");
    assert_eq!(read(&folder.join("film (1).txt")), "own");
}

/// What the reset deletes later is what the archive brought, file by file, whatever else came into
/// the folder while it was unpacked.
#[tokio::test]
async fn the_record_names_the_files_of_the_archive_and_nothing_written_meanwhile() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), json!({})).await;
    let folder = temp.path().join("dl");
    let archive = zip_of(&[("film.mkv", b"film"), ("Extras/extra.txt", b"extra")]);
    let package = seed_archives(&database, &folder, None, &[("own.zip", archive)]).await;
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let written = folder.clone();
    let writer = std::thread::spawn(move || {
        let mut number = 0_u32;
        while stopped.recv_timeout(std::time::Duration::from_millis(1))
            == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        {
            std::fs::write(written.join(format!("meanwhile-{number}.txt")), b"other")
                .expect("another file");
            number += 1;
        }
    });

    run_extraction(&database, temp.path(), package).await;
    drop(stop);
    writer.join().expect("writer");

    let plan = database.package_reset_plan(package).await.expect("plan");
    let recorded: Vec<PathBuf> = plan.unpack_outputs.iter().map(PathBuf::from).collect();
    let files: Vec<&PathBuf> = recorded.iter().filter(|path| !path.is_dir()).collect();
    assert_eq!(
        files,
        [
            &folder.join("Extras").join("extra.txt"),
            &folder.join("film.mkv")
        ]
    );
    assert!(recorded.contains(&folder.join("Extras")), "{recorded:?}");
}

/// Dissolving moves everything the folder holds, and some of it can be the other package's.
#[tokio::test]
async fn a_folder_named_like_the_package_stays_while_another_package_has_the_folder() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(
        temp.path(),
        json!({ "default_level": "delete", "unwrap_package_folder": true }),
    )
    .await;
    let folder = temp.path().join("Release");
    let archive = zip_bytes("Release/film.mkv", b"film");
    let package = seed_archives(&database, &folder, None, &[("own.zip", archive)]).await;
    add_package(&database, "other", &folder).await;

    run_extraction(&database, temp.path(), package).await;

    assert_eq!(names_in(&folder), ["Release"]);
    assert_eq!(read(&folder.join("Release/film.mkv")), "film");
}

#[tokio::test]
async fn sorting_takes_only_the_episodes_of_the_package() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (database, category, library) = prepared(temp.path()).await;
    let (package, folder) = sorted_package(
        &database,
        &library,
        category,
        "Show",
        &["Show.S01E01.720p.mkv"],
        &[],
    )
    .await;
    neighbour(&database, &folder, &["Show.S01E02.720p.mkv"]).await;

    run_extraction(&database, temp.path(), package).await;

    assert!(!folder.join("Show.S01E01.720p.mkv").exists());
    assert!(folder.join("Show.S01E02.720p.mkv").is_file());
}
