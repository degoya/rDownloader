//! `scheduler.before_move_copy_placed` (RD-1640-06): a move to another drive stopped while its
//! copy has no name yet keeps the original, and the next pass ends with one copy.
//!
//! `/dev/shm` is a file system of its own on every Linux, so the move copies as it does between
//! two disks.

use std::path::{Path, PathBuf};

use rd_core::failpoint::FailpointGuard;

use super::{finished, paused_package};

/// The names in `folder`, sorted.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(folder)
        .expect("list")
        .map(|entry| entry.expect("entry").file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The only name in `folder`, which has to be the temporary one of a copy.
fn aside(folder: &Path) -> PathBuf {
    let names = names(folder);
    assert_eq!(names.len(), 1, "{names:?}");
    assert!(names[0].ends_with(".rdmove"), "{names:?} has a final name");
    folder.join(&names[0])
}

async fn rename(database: &rd_db::Database, package: rd_core::PackageId, to: &Path) {
    database
        .rename_package_directory(package, "Moved".to_owned(), to.to_string_lossy().into())
        .await
        .expect("rename")
        .expect("package");
}

#[tokio::test]
async fn a_crash_before_a_copied_file_has_its_name_keeps_the_original() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let other = tempfile::tempdir_in("/dev/shm").expect("the second file system");
    let (scheduler, database, file, from) = paused_package(temporary.path()).await;
    finished::with_payload(&database, &file, &from).await;
    let to = other.path().join("Moved");
    rename(&database, file.package_id, &to).await;

    let guard = FailpointGuard::once("scheduler.before_move_copy_placed");
    scheduler
        .relocate_package(file.package_id)
        .await
        .expect("the interrupted pass");
    assert!(guard.fired(), "the crash point was never reached");
    drop(guard);

    let original = from.join(&file.file_name);
    assert_eq!(std::fs::read(&original).expect("original"), b"payload");
    let copy = aside(&to);
    assert_eq!(std::fs::read(&copy).expect("copy"), b"payload");
    let recorded = database.package_previous_destination(file.package_id);
    assert!(recorded.await.expect("read").is_some(), "forgotten");
    // What a stop during the copy leaves; it must not be taken for the file.
    std::fs::write(&copy, b"pay").expect("half a copy");

    scheduler
        .relocate_package(file.package_id)
        .await
        .expect("the resumed move");
    assert_eq!(names(&to), std::slice::from_ref(&file.file_name));
    let moved = std::fs::read(to.join(&file.file_name)).expect("moved payload");
    assert_eq!(moved, b"payload");
    assert!(!from.exists(), "the original stayed behind");
    let recorded = database.package_previous_destination(file.package_id);
    assert_eq!(recorded.await.expect("read"), None);
}

/// The same for what an unpack left beside the files, a folder of it: half of one must never
/// lie under its final name.
#[tokio::test]
async fn a_crash_before_a_copied_folder_has_its_name_keeps_the_original() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let other = tempfile::tempdir_in("/dev/shm").expect("the second file system");
    let (scheduler, database, file, from) = paused_package(temporary.path()).await;
    std::fs::create_dir_all(from.join("Extras").join("sub")).expect("folder");
    std::fs::write(from.join("Extras").join("a.txt"), b"one").expect("a");
    std::fs::write(from.join("Extras").join("sub").join("b.txt"), b"two").expect("b");
    let to = other.path().join("Moved");
    rename(&database, file.package_id, &to).await;

    let guard = FailpointGuard::once("scheduler.before_move_copy_placed");
    scheduler
        .relocate_package(file.package_id)
        .await
        .expect("the interrupted pass");
    assert!(guard.fired(), "the crash point was never reached");
    drop(guard);
    let left = std::fs::read(from.join("Extras").join("sub").join("b.txt"));
    assert_eq!(left.expect("original"), b"two");
    std::fs::remove_file(aside(&to).join("a.txt")).expect("half a copy");

    scheduler
        .relocate_package(file.package_id)
        .await
        .expect("the resumed move");
    assert_eq!(names(&to), ["Extras"]);
    assert_eq!(names(&to.join("Extras")), ["a.txt", "sub"]);
    let moved = std::fs::read(to.join("Extras").join("sub").join("b.txt"));
    assert_eq!(moved.expect("moved"), b"two");
    assert!(!from.exists(), "the original stayed behind");
    let recorded = database.package_previous_destination(file.package_id);
    assert_eq!(recorded.await.expect("read"), None);
}

/// RD-1660-10: the copy of an unpacked folder or file has its name and the original is still there.
/// The next pass ends with that one copy, also where a stranger's file made it take another name.
#[tokio::test]
async fn a_crash_before_an_unpacked_original_goes_ends_with_one_copy() {
    for (name, content, beside) in [
        ("Extras", "Extras/sub/b.txt", "Extras (1)"),
        ("notes.txt", "notes.txt", "notes (1).txt"),
    ] {
        for strangers in [false, true] {
            let temporary = tempfile::tempdir().expect("temporary directory");
            let other = tempfile::tempdir_in("/dev/shm").expect("the second file system");
            let (scheduler, database, file, from) = paused_package(temporary.path()).await;
            let to = other.path().join("Moved");
            let write = |path: &Path, content: &str| {
                std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
                std::fs::write(path, content).expect("write");
            };
            write(&from.join(content), "ours");
            if name == "Extras" {
                std::fs::create_dir(from.join("Extras").join("empty")).expect("folder");
            }
            if strangers {
                write(&to.join(content), "else");
            }
            let copy = if strangers { beside } else { name };
            let expected: Vec<&str> = if strangers {
                vec![beside, name]
            } else {
                vec![name]
            };
            let sorted = |mut names: Vec<String>| {
                names.sort_by_key(|name| !name.contains("(1)"));
                names
            };
            rename(&database, file.package_id, &to).await;

            let guard = FailpointGuard::once("scheduler.before_move_source_removed");
            scheduler
                .relocate_package(file.package_id)
                .await
                .expect("the interrupted pass");
            assert!(guard.fired(), "the crash point was never reached");
            drop(guard);
            assert!(from.join(content).exists(), "the original went");
            assert_eq!(sorted(names(&to)), expected);

            scheduler
                .relocate_package(file.package_id)
                .await
                .expect("the resumed move");
            assert_eq!(sorted(names(&to)), expected, "strangers: {strangers}");
            let moved = to.join(content.replacen(name, copy, 1));
            assert_eq!(std::fs::read(moved).expect("the copy"), b"ours");
            if strangers {
                let kept = std::fs::read(to.join(content)).expect("the stranger's");
                assert_eq!(kept, b"else");
            }
            assert!(!from.exists(), "the original stayed behind");
            let recorded = database.package_previous_destination(file.package_id);
            assert_eq!(recorded.await.expect("read"), None);
        }
    }
}
