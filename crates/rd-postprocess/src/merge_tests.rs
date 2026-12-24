//! What an unpacked tree does with the names that are taken in the package folder (RD-1650-06).

use std::path::Path;

use crate::{
    ArchiveLimits, ExtractRequest, MergeContext, Placed, RenamedEntry, extract_with_passwords,
    group_archive_sets, plan_merge,
};

fn write(path: &Path, content: &[u8]) {
    std::fs::create_dir_all(path.parent().expect("folder")).expect("folder");
    std::fs::write(path, content).expect("file");
}

fn read(path: &Path) -> String {
    String::from_utf8_lossy(&std::fs::read(path).expect("file")).into_owned()
}

/// The content of a split archive carries the names of its parts: each part stays what it was.
#[tokio::test]
async fn the_parts_of_a_split_archive_are_not_replaced_by_content_of_their_names() {
    let temp = tempfile::tempdir().expect("temporary directory");
    let source = temp.path().join("source");
    write(&source.join("a.7z.001"), b"first");
    write(&source.join("a.7z.002"), b"second");
    let whole = temp.path().join("whole.7z");
    sevenz_rust2::compress_to_path(&source, &whole).expect("compress 7z");
    let bytes = std::fs::read(&whole).expect("archive bytes");
    let (one, two) = bytes.split_at(bytes.len() / 2);
    let package = temp.path().join("dl");
    let parts = [package.join("a.7z.001"), package.join("a.7z.002")];
    write(&parts[0], one);
    write(&parts[1], two);

    let sets = group_archive_sets(&parts);
    assert_eq!(sets.len(), 1);
    let extraction = extract_with_passwords(
        ExtractRequest {
            set: &sets[0],
            destination: package.clone(),
            limits: ArchiveLimits::default(),
            rar_tool: None,
            merge: true,
            progress: None,
        },
        &[None],
    )
    .await
    .expect("extract split 7z");
    let context = MergeContext {
        needed: sets[0].volumes.clone(),
        ..MergeContext::default()
    };
    plan_merge(&extraction.staging.expect("staging"), &package, &context)
        .expect("plan")
        .carry_out()
        .expect("merge");

    assert!(std::fs::read(&parts[0]).expect("part") == one, "part 1");
    assert!(std::fs::read(&parts[1]).expect("part") == two, "part 2");
    assert_eq!(read(&package.join("a.7z (1).001")), "first");
    assert_eq!(read(&package.join("a.7z (1).002")), "second");
}

/// A staging folder and a package folder, each holding the given files.
fn folders(unpacked: &[(&str, &str)], there: &[(&str, &str)]) -> tempfile::TempDir {
    let temp = tempfile::tempdir().expect("temporary directory");
    for (folder, files) in [("staging", unpacked), ("dl", there)] {
        std::fs::create_dir_all(temp.path().join(folder)).expect("folder");
        for (name, content) in files {
            write(&temp.path().join(folder).join(name), content.as_bytes());
        }
    }
    temp
}

/// Merges and returns what was renamed, as `from > to`.
fn merge(temp: &tempfile::TempDir, archive_parts: &[&str]) -> Vec<String> {
    let package = temp.path().join("dl");
    let context = MergeContext {
        needed: archive_parts
            .iter()
            .map(|part| package.join(part))
            .collect(),
        ..MergeContext::default()
    };
    shown(&merge_with(temp, &context))
}

fn merge_with(temp: &tempfile::TempDir, context: &MergeContext) -> Placed {
    plan_merge(
        &temp.path().join("staging"),
        &temp.path().join("dl"),
        context,
    )
    .expect("plan")
    .carry_out()
    .expect("merge")
}

fn shown(placed: &Placed) -> Vec<String> {
    placed
        .renamed
        .iter()
        .map(|entry| {
            let shown = format!("{} > {}", entry.from.display(), entry.to.display());
            shown.replace('\\', "/")
        })
        .collect()
}

#[test]
fn a_file_is_replaced_and_a_folder_merged_as_ever() {
    let temp = folders(
        &[("info.txt", "new"), ("Extras/b.txt", "b")],
        &[("info.txt", "old"), ("Extras/a.txt", "a"), ("a.zip", "zip")],
    );

    assert!(merge(&temp, &["a.zip"]).is_empty());

    let package = temp.path().join("dl");
    assert_eq!(read(&package.join("info.txt")), "new");
    assert_eq!(read(&package.join("Extras/a.txt")), "a");
    assert_eq!(read(&package.join("Extras/b.txt")), "b");
}

/// An archive in a folder is compared by its place: a file of its name elsewhere is no part of it.
#[test]
fn only_the_part_itself_is_kept_and_not_every_file_of_its_name() {
    let temp = folders(
        &[("CD1/inner.zip", "one"), ("inner.zip", "two")],
        &[("CD1/inner.zip", "archive"), ("inner.zip", "old")],
    );

    assert_eq!(
        merge(&temp, &["CD1/inner.zip"]),
        ["CD1/inner.zip > CD1/inner (1).zip"]
    );

    let package = temp.path().join("dl");
    assert_eq!(read(&package.join("CD1/inner.zip")), "archive");
    assert_eq!(read(&package.join("CD1/inner (1).zip")), "one");
    assert_eq!(read(&package.join("inner.zip")), "two");
}

/// The other name is one neither the folder nor the archive has: the archive's own `a (1).zip`
/// keeps its name, whichever of the two moves first.
#[test]
fn another_name_never_takes_one_the_archive_brings_or_somebody_has() {
    let temp = folders(
        &[("a.zip", "content"), ("a (1).zip", "its own")],
        &[("a.zip", "archive"), ("a (2).zip", "somebody's")],
    );

    assert_eq!(merge(&temp, &["a.zip"]), ["a.zip > a (3).zip"]);

    let package = temp.path().join("dl");
    assert_eq!(read(&package.join("a.zip")), "archive");
    assert_eq!(read(&package.join("a (1).zip")), "its own");
    assert_eq!(read(&package.join("a (2).zip")), "somebody's");
    assert_eq!(read(&package.join("a (3).zip")), "content");
}

/// Without a record, what was renamed is found again by its bytes, or as the folder it is.
#[test]
fn a_rerun_gives_the_same_names() {
    let unpacked = [("a.zip", "content"), ("Extras/b.txt", "b")];
    let temp = folders(&unpacked, &[("a.zip", "archive"), ("Extras", "a file")]);
    let renamed = ["Extras > Extras (1)", "a.zip > a (1).zip"];

    assert_eq!(merge(&temp, &["a.zip"]), renamed);
    for (name, content) in unpacked {
        write(&temp.path().join("staging").join(name), content.as_bytes());
    }
    assert_eq!(merge(&temp, &["a.zip"]), renamed);

    let package = temp.path().join("dl");
    assert_eq!(std::fs::read_dir(&package).expect("list").count(), 4);
    assert_eq!(read(&package.join("Extras")), "a file");
    assert_eq!(read(&package.join("Extras (1)/b.txt")), "b");
}

/// A link to a folder stays too, whether a file or a folder comes; the folder it leads to is not
/// written to.
#[cfg(unix)]
#[test]
fn a_link_to_a_folder_stays() {
    let temp = folders(&[("one", "a file"), ("two/b.txt", "b")], &[]);
    let elsewhere = temp.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).expect("folder");
    let package = temp.path().join("dl");
    for name in ["one", "two"] {
        std::os::unix::fs::symlink(&elsewhere, package.join(name)).expect("link");
    }

    assert_eq!(merge(&temp, &[]), ["one > one (1)", "two > two (1)"]);

    for name in ["one", "two"] {
        assert!(package.join(name).is_symlink(), "{name}");
    }
    assert_eq!(std::fs::read_dir(&elsewhere).expect("list").count(), 0);
}

/// Windows and most macOS drives find the archive in whatever case its name is written.
#[cfg(windows)]
#[test]
fn a_part_is_known_in_other_case() {
    let temp = folders(&[("A.ZIP", "content")], &[("a.zip", "archive")]);

    assert_eq!(merge(&temp, &["a.zip"]), ["A.ZIP > A (1).ZIP"]);

    assert_eq!(read(&temp.path().join("dl/a.zip")), "archive");
}

/// A file another archive of the package put there stays; the incoming one is stored beside it.
#[test]
fn another_archives_file_is_not_replaced() {
    let temp = folders(
        &[("info.txt", "b"), ("Extras/b.txt", "b"), ("same.txt", "s")],
        &[
            ("info.txt", "a"),
            ("Extras/b.txt", "a"),
            ("same.txt", "s"),
            ("own.txt", "o"),
        ],
    );
    let context = MergeContext {
        others: ["info.txt", "Extras/b.txt", "same.txt"]
            .map(Into::into)
            .into(),
        ..MergeContext::default()
    };

    let placed = merge_with(&temp, &context);

    assert_eq!(
        shown(&placed),
        ["Extras/b.txt > Extras/b (1).txt", "info.txt > info (1).txt"]
    );
    // The file with the same bytes is the other archive's, and there once.
    assert_eq!(
        placed.files,
        ["Extras/b (1).txt", "info (1).txt"].map(std::path::PathBuf::from)
    );
    assert_eq!(placed.already, [std::path::PathBuf::from("same.txt")]);
    let package = temp.path().join("dl");
    assert_eq!(read(&package.join("info.txt")), "a");
    assert_eq!(read(&package.join("info (1).txt")), "b");
    assert_eq!(read(&package.join("Extras/b.txt")), "a");
    assert_eq!(std::fs::read_dir(&package).expect("list").count(), 5);
}

/// The record of an earlier run says which files are the archive's own: they are replaced, also
/// one that a stop left cut short, and the other name stays the same when its own is free by now.
#[test]
fn an_archives_own_files_are_replaced_by_the_record_of_an_earlier_run() {
    let temp = folders(
        &[("film.mkv", "whole film"), ("info.txt", "from b")],
        &[("film.mkv", "whole"), ("info (1).txt", "from")],
    );
    let context = MergeContext {
        own: Placed {
            files: ["film.mkv", "info (1).txt"].map(Into::into).into(),
            renamed: vec![RenamedEntry {
                from: "info.txt".into(),
                to: "info (1).txt".into(),
            }],
            ..Placed::default()
        },
        ..MergeContext::default()
    };

    let placed = merge_with(&temp, &context);

    assert_eq!(placed, context.own);
    let package = temp.path().join("dl");
    assert_eq!(std::fs::read_dir(&package).expect("list").count(), 2);
    assert_eq!(read(&package.join("film.mkv")), "whole film");
    assert_eq!(read(&package.join("info (1).txt")), "from b");
}

/// Once a volume was deleted, content may take its name. A rerun takes that file for the volume
/// again, and by the record and its bytes it is the archive's own: no second copy.
#[test]
fn content_under_the_name_of_a_deleted_volume_is_not_copied_by_a_rerun() {
    let temp = folders(&[("b.zip", "content")], &[("b.zip", "content")]);
    let context = MergeContext {
        needed: vec![temp.path().join("dl/b.zip")],
        own: Placed {
            files: vec!["b.zip".into()],
            ..Placed::default()
        },
        ..MergeContext::default()
    };

    assert_eq!(merge_with(&temp, &context), context.own);

    assert_eq!(
        std::fs::read_dir(temp.path().join("dl"))
            .expect("list")
            .count(),
        1
    );
}

/// RD-1650-04: what an archive creates is noted folder by folder and file by file; a folder that
/// was there is not its own, unless an earlier run over the archive created it.
#[test]
fn the_folders_an_archive_creates_are_noted_and_those_that_were_there_are_not() {
    let unpacked = [("Extras/a.txt", "a"), ("New/Deep/b.txt", "b")];
    let temp = folders(&unpacked, &[("Extras/mine.txt", "mine")]);
    let first = merge_with(&temp, &MergeContext::default());
    assert_eq!(
        first.folders,
        ["New", "New/Deep"].map(std::path::PathBuf::from)
    );
    assert_eq!(
        first.files,
        ["Extras/a.txt", "New/Deep/b.txt"].map(std::path::PathBuf::from)
    );

    for (name, content) in unpacked {
        write(&temp.path().join("staging").join(name), content.as_bytes());
    }
    let again = MergeContext {
        own: first.clone(),
        ..MergeContext::default()
    };
    assert_eq!(merge_with(&temp, &again), first);
}

/// RD-1650-04: a file that was there is noted as replaced, and stays so in a later run; the
/// archive's own output of an earlier run is not.
#[test]
fn a_file_that_was_there_is_noted_as_replaced_and_the_archives_own_is_not() {
    let unpacked = [("film.txt", "film"), ("info.txt", "info")];
    let temp = folders(&unpacked, &[("info.txt", "a person's")]);
    let first = merge_with(&temp, &MergeContext::default());
    assert_eq!(first.replaced, [std::path::PathBuf::from("info.txt")]);

    for (name, content) in unpacked {
        write(&temp.path().join("staging").join(name), content.as_bytes());
    }
    let again = MergeContext {
        own: first.clone(),
        ..MergeContext::default()
    };
    assert_eq!(merge_with(&temp, &again), first);
}
