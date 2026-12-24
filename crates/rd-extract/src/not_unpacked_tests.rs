//! A package with an archive no program is there for (RD-1650-25): it is "not unpacked", nothing
//! that a later run needs is deleted, moved or sorted, and that run finishes it.

use std::{os::unix::fs::PermissionsExt as _, path::Path};

use rd_core::{PackageId, PackageState, PostprocessKind, PostprocessState};
use rd_db::Database;
use serde_json::json;

use crate::{
    ExtractionTrigger,
    direct_unpack_tests::stand_in,
    tests::{extraction_inner, zip_bytes},
    unpack_same_names_tests::{names_in, read, zip_of},
    unpack_subfolder_tests::{database_with, seed_archives},
};

/// A volume [`stand_in`] can unpack.
const VOLUME: &[u8] = b"1/1\nfilm";
const EVERYTHING: [&str; 6] = [
    "a.zip",
    "film.part1.rar",
    "info.nfo",
    "r.par2",
    "r.vol0+1.par2",
    "text.txt",
];

/// The settings of a package that deletes whatever it can, with its unpack program at `unrar`.
fn settings(unrar: &Path, extra: serde_json::Value) -> serde_json::Value {
    let mut settings = json!({
        "default_level": "delete",
        "delete_par2": true,
        "cleanup_extensions": ["nfo", "par2", "rar", "zip"],
        "recursive_unpack": true,
        "rar_tool": "unrar",
        "rar_executable": unrar,
    });
    let extra = extra.as_object().cloned().unwrap_or_default();
    settings.as_object_mut().expect("settings").extend(extra);
    settings
}

async fn run(database: &Database, temp: &Path, package: PackageId, trigger: ExtractionTrigger) {
    let inner = extraction_inner(database, temp);
    crate::package_job::run_package(&inner, package, trigger)
        .await
        .expect("the pipeline");
}

async fn outcome(database: &Database, package: PackageId) -> (PackageState, Option<String>) {
    let package = database.get_package(package).await.expect("package");
    let package = package.expect("the package");
    let result = package.extraction_result.map(|result| result.to_string());
    (package.state, result)
}

fn not_unpacked() -> (PackageState, Option<String>) {
    (PackageState::Completed, Some("not_unpacked".to_owned()))
}

fn unpacked() -> (PackageState, Option<String>) {
    (PackageState::Completed, Some("success".to_owned()))
}

async fn seed(database: &Database, folder: &Path) -> PackageId {
    seed_archives(
        database,
        folder,
        None,
        &[
            ("a.zip", zip_bytes("text.txt", b"text")),
            ("film.part1.rar", VOLUME.to_vec()),
            ("info.nfo", b"info".to_vec()),
            ("r.par2", b"PAR2 index".to_vec()),
            ("r.vol0+1.par2", b"PAR2 volume".to_vec()),
        ],
    )
    .await
}

#[tokio::test]
async fn without_the_unpack_program_everything_stays_and_a_later_run_finishes() {
    for trigger in [ExtractionTrigger::Auto, ExtractionTrigger::Manual] {
        let temp = tempfile::tempdir().expect("tempdir");
        let unrar = temp.path().join("unrar");
        let database = database_with(temp.path(), settings(&unrar, json!({}))).await;
        let folder = temp.path().join("dl");
        let package = seed(&database, &folder).await;

        run(&database, temp.path(), package, trigger).await;

        assert_eq!(outcome(&database, package).await, not_unpacked());
        assert_eq!(names_in(&folder), EVERYTHING, "{trigger:?}");
        let steps = database
            .list_postprocess_steps(&package.to_string())
            .await
            .expect("steps");
        let rar = steps
            .iter()
            .find(|step| step.kind == PostprocessKind::ExtractRar)
            .expect("RAR step");
        assert_eq!(rar.state, PostprocessState::Skipped);
        assert_eq!(rar.code.as_deref(), Some("extract.no_tool"));

        stand_in(temp.path());
        run(&database, temp.path(), package, ExtractionTrigger::Manual).await;

        assert_eq!(outcome(&database, package).await, unpacked());
        assert_eq!(
            names_in(&folder),
            ["payload.bin", "text.txt"],
            "{trigger:?}"
        );
        assert_eq!(read(&folder.join("payload.bin")), "film");
    }
}

/// The outer archive is gone by the time the inner one turns out to need the program.
#[tokio::test]
async fn an_inner_archive_without_its_program_stays_and_a_later_run_finds_it() {
    let temp = tempfile::tempdir().expect("tempdir");
    let unrar = temp.path().join("unrar");
    let database = database_with(temp.path(), settings(&unrar, json!({}))).await;
    let folder = temp.path().join("dl");
    let outer = zip_of(&[("CD1/film.part1.rar", VOLUME), ("CD1/cover.txt", b"cover")]);
    let package = seed_archives(&database, &folder, None, &[("outer.zip", outer)]).await;

    run(&database, temp.path(), package, ExtractionTrigger::Auto).await;

    assert_eq!(outcome(&database, package).await, not_unpacked());
    let disc = folder.join("CD1");
    assert_eq!(names_in(&disc), ["cover.txt", "film.part1.rar"]);

    stand_in(temp.path());
    run(&database, temp.path(), package, ExtractionTrigger::Manual).await;

    assert_eq!(outcome(&database, package).await, unpacked());
    assert_eq!(names_in(&disc), ["cover.txt", "payload.bin"]);
}

/// "Move" would take the archives away from the later run.
#[tokio::test]
async fn an_upload_copies_a_package_that_is_not_unpacked() {
    let temp = tempfile::tempdir().expect("tempdir");
    let calls = temp.path().join("calls.txt");
    let rclone = temp.path().join("rclone");
    // A question about the destination is answered with "nothing there".
    let script = format!(
        "#!/bin/sh\necho \"$1\" >> '{}'\n[ \"$1\" = lsjson ] && echo '[]'\nexit 0\n",
        calls.display()
    );
    std::fs::write(&rclone, script).expect("fake rclone");
    std::fs::set_permissions(&rclone, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let upload = json!({
        "upload_enabled": true,
        "upload_remote": "nas:films",
        "upload_mode": "move",
        "rclone_executable": rclone,
    });
    let unrar = temp.path().join("unrar");
    let database = database_with(temp.path(), settings(&unrar, upload)).await;
    let folder = temp.path().join("dl");
    let package = seed(&database, &folder).await;

    run(&database, temp.path(), package, ExtractionTrigger::Auto).await;

    assert_eq!(outcome(&database, package).await, not_unpacked());
    assert_eq!(names_in(&folder), EVERYTHING);
    let calls = read(&calls);
    assert!(calls.lines().any(|verb| verb == "copy"), "{calls}");
    assert!(calls.lines().all(|verb| verb != "move"), "{calls}");
}
