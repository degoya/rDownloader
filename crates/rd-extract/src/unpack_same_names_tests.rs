//! An archive whose content has a name that is taken in the package folder (RD-1650-06): by the
//! archive itself, by another archive's file, by a folder, by a file.

use std::{io::Write as _, path::Path};

use rd_core::{PackageId, PostprocessKind, PostprocessState, PostprocessStep};
use rd_db::Database;
use zip::write::SimpleFileOptions;

use crate::{
    tests::{run_extraction, zip_bytes},
    unpack_subfolder_tests::{database_with, seed_archives, unpack_again},
};

pub(crate) fn zip_of(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, content) in members {
        zip.start_file(*name, SimpleFileOptions::default())
            .expect("start member");
        zip.write_all(content).expect("write member");
    }
    zip.finish().expect("finish ZIP").into_inner()
}

/// The names in `folder`, sorted.
pub(crate) fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .expect("package folder")
        .map(|entry| {
            let entry = entry.expect("entry");
            entry.file_name().to_string_lossy().into_owned()
        })
        .collect();
    names.sort();
    names
}

pub(crate) fn read(path: &Path) -> String {
    String::from_utf8_lossy(&std::fs::read(path).expect("file")).into_owned()
}

async fn unpack_step(database: &Database, package_id: PackageId) -> PostprocessStep {
    let mut steps = database
        .list_postprocess_steps(&package_id.to_string())
        .await
        .expect("steps");
    steps.retain(|step| step.kind == PostprocessKind::ExtractZip);
    assert_eq!(steps.len(), 1, "{steps:?}");
    steps.remove(0)
}

/// What each unpack step said, by archive: its code and the names it gave.
pub(crate) async fn unpack_codes(
    database: &Database,
    package_id: PackageId,
) -> Vec<(String, Option<String>)> {
    let mut steps = database
        .list_postprocess_steps(&package_id.to_string())
        .await
        .expect("steps");
    steps.retain(|step| step.kind == PostprocessKind::ExtractZip);
    steps.sort_by(|one, other| one.source_path.cmp(&other.source_path));
    steps
        .into_iter()
        .map(|step| {
            let names = step.params.get("names").cloned();
            (step.code.expect("code"), names)
        })
        .collect()
}

#[tokio::test]
async fn content_named_like_its_archive_survives_the_deletion_of_the_archive() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(
        temp.path(),
        serde_json::json!({ "default_level": "delete" }),
    )
    .await;
    let destination = temp.path().join("dl");
    let package_id = seed_archives(
        &database,
        &destination,
        None,
        &[(
            "a.zip",
            zip_of(&[("a.zip", b"content"), ("b.txt", b"other")]),
        )],
    )
    .await;

    run_extraction(&database, temp.path(), package_id).await;

    assert_eq!(names_in(&destination), ["a (1).zip", "b.txt"]);
    assert_eq!(read(&destination.join("a (1).zip")), "content");
    let step = unpack_step(&database, package_id).await;
    assert_eq!(step.state, PostprocessState::Completed);
    assert_eq!(
        step.code.as_deref(),
        Some("postprocess.unpack_completed_renamed")
    );
    assert_eq!(
        step.params.get("names").map(String::as_str),
        Some("a.zip → a (1).zip")
    );
    assert_eq!(step.params.get("count").map(String::as_str), Some("2"));
    assert_eq!(step.params.get("renamed").map(String::as_str), Some("1"));
}

/// Where a file system takes `A.ZIP` and `a.zip` for one name, the content gets another one;
/// elsewhere both names are free. The content is there either way.
#[tokio::test]
async fn content_named_like_its_archive_in_other_case_survives_too() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(
        temp.path(),
        serde_json::json!({ "default_level": "delete" }),
    )
    .await;
    let destination = temp.path().join("dl");
    let archive = zip_bytes("A.ZIP", b"content");
    let package_id = seed_archives(&database, &destination, None, &[("a.zip", archive)]).await;

    run_extraction(&database, temp.path(), package_id).await;

    let names = names_in(&destination);
    assert_eq!(names.len(), 1, "{names:?}");
    assert_eq!(read(&destination.join(&names[0])), "content");
}

#[tokio::test]
async fn an_archive_that_stays_is_not_replaced_and_a_rerun_adds_no_second_copy() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), serde_json::json!({})).await;
    let destination = temp.path().join("dl");
    let archive = zip_bytes("a.zip", b"content");
    let package_id =
        seed_archives(&database, &destination, None, &[("a.zip", archive.clone())]).await;

    run_extraction(&database, temp.path(), package_id).await;
    unpack_again(&database, temp.path(), package_id).await;

    assert_eq!(names_in(&destination), ["a (1).zip", "a.zip"]);
    assert_eq!(read(&destination.join("a (1).zip")), "content");
    assert_eq!(std::fs::read(destination.join("a.zip")).ok(), Some(archive));
}

/// An inner archive is always deleted after its unpack, so its content of the same name went
/// with it.
#[tokio::test]
async fn an_inner_archive_that_holds_its_own_name_is_unpacked_to_the_end() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database =
        database_with(temp.path(), serde_json::json!({ "recursive_unpack": true })).await;
    let destination = temp.path().join("dl");
    let innermost = zip_bytes("payload.txt", b"payload");
    let inner = zip_bytes("inner.zip", &innermost);
    let outer = zip_bytes("inner.zip", &inner);
    let package_id = seed_archives(&database, &destination, None, &[("outer.zip", outer)]).await;

    run_extraction(&database, temp.path(), package_id).await;

    assert_eq!(names_in(&destination), ["outer.zip", "payload.txt"]);
    assert_eq!(read(&destination.join("payload.txt")), "payload");
}

#[tokio::test]
async fn a_folder_stays_with_its_content_when_an_archive_brings_a_file_of_its_name() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), serde_json::json!({})).await;
    let destination = temp.path().join("dl");
    std::fs::create_dir_all(destination.join("Extras")).expect("folder");
    std::fs::write(destination.join("Extras/keep.txt"), b"kept").expect("file");
    let archive = zip_bytes("Extras", b"a file");
    let package_id = seed_archives(&database, &destination, None, &[("a.zip", archive)]).await;

    run_extraction(&database, temp.path(), package_id).await;

    assert_eq!(read(&destination.join("Extras/keep.txt")), "kept");
    assert_eq!(read(&destination.join("Extras (1)")), "a file");
}

#[tokio::test]
async fn a_file_stays_when_an_archive_brings_a_folder_of_its_name() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), serde_json::json!({})).await;
    let destination = temp.path().join("dl");
    std::fs::create_dir_all(&destination).expect("destination");
    std::fs::write(destination.join("Extras"), b"kept").expect("file");
    let archive = zip_bytes("Extras/extra.txt", b"extra");
    let package_id = seed_archives(&database, &destination, None, &[("a.zip", archive)]).await;

    run_extraction(&database, temp.path(), package_id).await;
    unpack_again(&database, temp.path(), package_id).await;

    assert_eq!(names_in(&destination), ["Extras", "Extras (1)", "a.zip"]);
    assert_eq!(read(&destination.join("Extras")), "kept");
    assert_eq!(read(&destination.join("Extras (1)/extra.txt")), "extra");
}

/// Both files are there, the step names the renamed one, and a second run changes nothing.
#[tokio::test]
async fn of_two_archives_with_a_file_of_one_name_both_files_are_there() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), serde_json::json!({})).await;
    let destination = temp.path().join("dl");
    let package_id = seed_archives(
        &database,
        &destination,
        None,
        &[
            ("a.zip", zip_bytes("info.txt", b"from a")),
            ("b.zip", zip_bytes("info.txt", b"from b")),
        ],
    )
    .await;

    for run in ["first", "second"] {
        if run == "first" {
            run_extraction(&database, temp.path(), package_id).await;
        } else {
            unpack_again(&database, temp.path(), package_id).await;
        }
        assert_eq!(
            names_in(&destination),
            ["a.zip", "b.zip", "info (1).txt", "info.txt"],
            "{run}"
        );
        assert_eq!(read(&destination.join("info.txt")), "from a", "{run}");
        assert_eq!(read(&destination.join("info (1).txt")), "from b", "{run}");
        let said = unpack_codes(&database, package_id).await;
        assert_eq!(
            said,
            [
                ("postprocess.unpack_completed".to_owned(), None),
                (
                    "postprocess.unpack_completed_renamed".to_owned(),
                    Some("info.txt → info (1).txt".to_owned())
                )
            ],
            "{run}"
        );
    }
}

#[tokio::test]
async fn of_two_archives_with_the_same_file_it_is_there_once_and_nothing_is_said() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), serde_json::json!({})).await;
    let destination = temp.path().join("dl");
    let package_id = seed_archives(
        &database,
        &destination,
        None,
        &[
            ("a.zip", zip_bytes("info.txt", b"the same")),
            ("b.zip", zip_bytes("info.txt", b"the same")),
        ],
    )
    .await;

    run_extraction(&database, temp.path(), package_id).await;

    assert_eq!(names_in(&destination), ["a.zip", "b.zip", "info.txt"]);
    let plain = ("postprocess.unpack_completed".to_owned(), None);
    assert_eq!(
        unpack_codes(&database, package_id).await,
        [plain.clone(), plain]
    );
}

/// What the program does with a file no archive of the package put there: it is replaced.
#[tokio::test]
async fn a_file_that_was_in_the_folder_before_is_replaced() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), serde_json::json!({})).await;
    let destination = temp.path().join("dl");
    std::fs::create_dir_all(&destination).expect("destination");
    std::fs::write(destination.join("info.txt"), b"from before").expect("file");
    let archive = zip_bytes("info.txt", b"from a");
    let package_id = seed_archives(&database, &destination, None, &[("a.zip", archive)]).await;

    run_extraction(&database, temp.path(), package_id).await;

    assert_eq!(names_in(&destination), ["a.zip", "info.txt"]);
    assert_eq!(read(&destination.join("info.txt")), "from a");
}

/// An archive found in a folder is unpacked beside itself, not into the package folder (owner,
/// 2026-12-24), and one inside that one as well; one in the package folder stays there.
#[tokio::test]
async fn an_inner_archive_in_a_folder_is_unpacked_beside_itself() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database =
        database_with(temp.path(), serde_json::json!({ "recursive_unpack": true })).await;
    let destination = temp.path().join("dl");
    let innermost = zip_bytes("deep.txt", b"deep");
    let inner = zip_of(&[("payload.txt", b"payload"), ("more/last.zip", &innermost)]);
    let loose = zip_bytes("loose.txt", b"loose");
    let outer = zip_of(&[
        ("CD1/inner.zip", &inner),
        ("CD1/cover.txt", b"cover"),
        ("loose.zip", &loose),
    ]);
    let package_id = seed_archives(&database, &destination, None, &[("outer.zip", outer)]).await;

    for run in ["first", "second"] {
        if run == "first" {
            run_extraction(&database, temp.path(), package_id).await;
        } else {
            unpack_again(&database, temp.path(), package_id).await;
        }
        assert_eq!(
            names_in(&destination),
            ["CD1", "loose.txt", "outer.zip"],
            "{run}"
        );
        let disc = destination.join("CD1");
        assert_eq!(
            names_in(&disc),
            ["cover.txt", "more", "payload.txt"],
            "{run}"
        );
        assert_eq!(names_in(&disc.join("more")), ["deep.txt"], "{run}");
    }
}

/// A folder a person had there is not recorded as the package's: a full reset leaves it.
#[tokio::test]
async fn the_folder_an_inner_archive_lies_in_is_not_recorded_as_new() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database =
        database_with(temp.path(), serde_json::json!({ "recursive_unpack": true })).await;
    let destination = temp.path().join("dl");
    std::fs::create_dir_all(destination.join("CD1")).expect("folder");
    let inner = zip_bytes("payload.txt", b"payload");
    let outer = zip_of(&[("CD1/inner.zip", &inner)]);
    let package_id = seed_archives(&database, &destination, None, &[("outer.zip", outer)]).await;

    run_extraction(&database, temp.path(), package_id).await;

    let plan = database.package_reset_plan(package_id).await.expect("plan");
    let disc = destination.join("CD1");
    let payload = disc.join("payload.txt").to_string_lossy().into_owned();
    assert!(plan.unpack_outputs.contains(&payload), "{plan:?}");
    let folder = format!("{}/", disc.to_string_lossy());
    assert!(!plan.unpack_outputs.contains(&folder), "{plan:?}");
}
