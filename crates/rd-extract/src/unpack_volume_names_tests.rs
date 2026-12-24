//! Content of one archive under the name of a file the package still needs (RD-1650-06): a volume
//! of another archive, or a PAR2 file.

use std::path::Path;

use serde_json::json;

use crate::{
    tests::{run_extraction, zip_bytes},
    unpack_same_names_tests::{names_in, read, unpack_codes, zip_of},
    unpack_subfolder_tests::{database_with, seed_archives},
};

/// `7z a -mx=0` of `payload.txt`, which holds `from b`.
const SEVEN_ZIP: &str = "377abcaf271c00043a1a95f5060000000000000042000000000000000102d677\
                         66726f6d20620104060001090600070b01000101000c0600080a01bb650ff900\
                         0005011119007000610079006c006f00610064002e007400780074000000150601\
                         002080a4810000";

fn seven_zip() -> Vec<u8> {
    (0..SEVEN_ZIP.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&SEVEN_ZIP[at..at + 2], 16).expect("a byte"))
        .collect()
}

/// Unpacks the files, given as finished downloads of one package, and returns what the ZIP steps
/// said by archive.
async fn unpacked(
    temp: &Path,
    settings: serde_json::Value,
    files: &[(&str, Vec<u8>)],
) -> Vec<(String, Option<String>)> {
    let database = database_with(temp, settings).await;
    let package_id = seed_archives(&database, &temp.join("dl"), None, files).await;
    run_extraction(&database, temp, package_id).await;
    unpack_codes(&database, package_id).await
}

fn renamed(names: &str) -> (String, Option<String>) {
    (
        "postprocess.unpack_completed_renamed".to_owned(),
        Some(names.to_owned()),
    )
}

#[tokio::test]
async fn content_named_like_another_archive_leaves_it_to_be_unpacked() {
    let temp = tempfile::tempdir().expect("tempdir");
    let said = unpacked(
        temp.path(),
        json!({ "default_level": "delete" }),
        &[
            ("a.zip", zip_of(&[("b.zip", b"content"), ("a.txt", b"a")])),
            ("b.zip", zip_bytes("b.txt", b"b")),
        ],
    )
    .await;

    let folder = temp.path().join("dl");
    assert_eq!(names_in(&folder), ["a.txt", "b (1).zip", "b.txt"]);
    assert_eq!(read(&folder.join("b (1).zip")), "content");
    assert_eq!(read(&folder.join("b.txt")), "b");
    assert_eq!(said[0], renamed("b.zip → b (1).zip"));
}

#[tokio::test]
async fn content_named_like_a_part_of_another_archive_leaves_it_to_be_unpacked() {
    let temp = tempfile::tempdir().expect("tempdir");
    let whole = seven_zip();
    let (one, two) = whole.split_at(whole.len() / 2);
    let said = unpacked(
        temp.path(),
        json!({ "default_level": "delete" }),
        &[
            ("a.zip", zip_bytes("b.7z.002", b"content")),
            ("b.7z.001", one.to_vec()),
            ("b.7z.002", two.to_vec()),
        ],
    )
    .await;

    let folder = temp.path().join("dl");
    assert_eq!(names_in(&folder), ["b.7z (1).002", "payload.txt"]);
    assert_eq!(read(&folder.join("b.7z (1).002")), "content");
    assert_eq!(read(&folder.join("payload.txt")), "from b");
    assert_eq!(said, [renamed("b.7z.002 → b.7z (1).002")]);
}

/// The other archive is unpacked first: while it stays it keeps its name, and once it is deleted
/// the name is free.
#[tokio::test]
async fn an_archive_unpacked_before_keeps_its_name_while_it_is_there() {
    let archive = zip_bytes("b.txt", b"b");
    for (level, names) in [
        ("unpack", vec!["b (1).zip", "b.txt", "b.zip", "z.zip"]),
        ("delete", vec!["b.txt", "b.zip"]),
    ] {
        let temp = tempfile::tempdir().expect("tempdir");
        unpacked(
            temp.path(),
            json!({ "default_level": level }),
            &[
                ("b.zip", archive.clone()),
                ("z.zip", zip_bytes("b.zip", b"content")),
            ],
        )
        .await;

        let folder = temp.path().join("dl");
        assert_eq!(names_in(&folder), names, "{level}");
        let kept = std::fs::read(folder.join("b.zip")).expect("b.zip");
        assert_eq!(kept == archive, level == "unpack", "{level}");
    }
}

#[tokio::test]
async fn inner_archives_of_one_pass_are_all_unpacked() {
    let temp = tempfile::tempdir().expect("tempdir");
    let last = zip_bytes("last.txt", b"last");
    let a = zip_bytes("b.zip", &last);
    let b = zip_bytes("b.txt", b"b");
    unpacked(
        temp.path(),
        json!({ "recursive_unpack": true }),
        &[("outer.zip", zip_of(&[("a.zip", &a), ("b.zip", &b)]))],
    )
    .await;

    assert_eq!(
        names_in(&temp.path().join("dl")),
        ["b.txt", "last.txt", "outer.zip"]
    );
}

/// The PAR2 files are deleted after the unpack, and content of their names is not.
#[tokio::test]
async fn content_named_like_a_par2_file_survives_the_deletion_of_the_par2_files() {
    let temp = tempfile::tempdir().expect("tempdir");
    unpacked(
        temp.path(),
        json!({ "default_level": "delete", "delete_par2": true, "cleanup_extensions": [] }),
        &[
            (
                "a.zip",
                zip_of(&[("r.par2", b"index"), ("r.vol0+1.par2", b"volume")]),
            ),
            ("r.par2", b"PAR2 index".to_vec()),
            ("r.vol0+1.par2", b"PAR2 volume".to_vec()),
        ],
    )
    .await;

    let folder = temp.path().join("dl");
    assert_eq!(names_in(&folder), ["r (1).par2", "r.vol0+1 (1).par2"]);
    assert_eq!(read(&folder.join("r (1).par2")), "index");
    assert_eq!(read(&folder.join("r.vol0+1 (1).par2")), "volume");
}
