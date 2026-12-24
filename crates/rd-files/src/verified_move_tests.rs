//! The verified move against a real disk (RD-150-02, RD-1560-25).

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

use super::{
    PlacedCopy, VerifiedMoveError, copy_aside, copy_verified, move_temporary_of, place_verified,
    put_in_place, release_source, verified_move_file,
};
#[cfg(unix)]
use super::{discard_aside, rename_into};

/// Bytes the move read, per path: the read counter the two-pass case checks. Paths are unique
/// per test, so cases running at once do not see each other's reads.
static READS: LazyLock<Mutex<HashMap<PathBuf, u64>>> = LazyLock::new(Mutex::default);

/// Copies to damage, by the original they are made from: see [`damage_copy_of`].
static DAMAGED: LazyLock<Mutex<HashMap<PathBuf, PathBuf>>> = LazyLock::new(Mutex::default);

/// Has the next copy of `original` hold one wrong byte when it is read back, as a disk that wrote
/// something else than it was given would.
///
/// The change happens in [`count_read`] at the original's end: every byte of the copy is written
/// by then and none is read back yet.
fn damage_copy_of(original: &Path, copy: PathBuf) {
    DAMAGED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(original.to_path_buf(), copy);
}

/// Has somebody write to `original` while it is copied.
fn change_during_copy(original: &Path) {
    damage_copy_of(original, original.to_path_buf());
}

fn damage(copy: &Path) {
    let mut bytes = std::fs::read(copy).expect("the copy is written");
    bytes[0] ^= 0xff;
    std::fs::write(copy, bytes).expect("damage the copy");
}

pub(super) fn count_read(path: &Path, bytes: usize) {
    let damaged = DAMAGED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(path)
        .cloned()
        .filter(|_| bytes == 0);
    match damaged {
        Some(original) if original == path => std::fs::write(path, b"written to").expect("change"),
        Some(copy) => damage(&copy),
        None => {}
    }
    let mut reads = READS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *reads.entry(path.to_path_buf()).or_default() += bytes as u64;
}

fn reads_of(path: &Path) -> u64 {
    READS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(path)
        .copied()
        .unwrap_or_default()
}

/// RD-1560-25: the cross-device path reads the bytes twice - the original once, hashed while
/// it is copied, and the copy once, to verify it - where it read them three times. The check
/// stays: the copy is read back whole. Driven directly, as a test cannot make `rename` answer
/// `EXDEV`; several buffers' worth, so the counting covers more than one read.
#[tokio::test]
async fn a_cross_device_move_reads_the_bytes_at_most_twice_and_still_verifies() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("large.bin");
    let to = directory.path().join("moved.bin");
    let payload: Vec<u8> = (0..3 * 1024 * 1024 + 17_u32)
        .map(|index| (index % 253) as u8)
        .collect();
    tokio::fs::write(&from, &payload).await.expect("write");
    let size = payload.len() as u64;

    let placed = copy_verified(&from, &to).await.expect("copy");
    release_source(&from, &placed).await.expect("release");

    let original = reads_of(&from);
    let copy = reads_of(&move_temporary_of(&to));
    assert_eq!(original, size, "the original is read once");
    assert_eq!(copy, size, "the copy is read back whole to verify it");
    assert!(original + copy <= 2 * size);
    assert!(placed.digest.is_some());
    assert!(!from.exists());
    assert_eq!(tokio::fs::read(&to).await.expect("read"), payload);
}

#[tokio::test]
async fn a_move_within_one_device_renames_and_leaves_nothing_to_release() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("a.bin");
    let to = directory.path().join("b.bin");
    tokio::fs::write(&from, b"payload").await.expect("write");

    let placed = verified_move_file(&from, &to).await.expect("move");

    assert!(!placed.source_remains);
    assert_eq!(placed.size_bytes, 7);
    assert!(!from.exists());
    assert_eq!(tokio::fs::read(&to).await.expect("read"), b"payload");
}

/// The cross-device path, driven directly: a test cannot make `rename` answer `EXDEV`.
#[tokio::test]
async fn a_copy_is_verified_before_the_original_is_released() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("a.bin");
    let to = directory.path().join("b.bin");
    tokio::fs::write(&from, b"payload").await.expect("write");

    let placed = copy_verified(&from, &to).await.expect("copy");
    assert!(
        placed.source_remains,
        "the original stays until it is released"
    );
    assert!(from.exists() && to.exists());
    assert!(placed.digest.is_some());
    assert!(
        !move_temporary_of(&to).exists(),
        "the temporary name is gone"
    );

    release_source(&from, &placed).await.expect("release");
    assert!(!from.exists());
    assert_eq!(tokio::fs::read(&to).await.expect("read"), b"payload");
}

/// A stop after the rename into place: both copies exist and are identical. The next
/// attempt verifies instead of filing a second copy under another name.
#[tokio::test]
async fn an_identical_target_is_the_resume_of_a_stopped_move() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("a.bin");
    let to = directory.path().join("b.bin");
    tokio::fs::write(&from, b"payload").await.expect("write");
    tokio::fs::write(&to, b"payload").await.expect("write");

    let placed = verified_move_file(&from, &to).await.expect("resume");

    assert!(placed.digest.is_some());
    assert!(!from.exists());
    assert_eq!(tokio::fs::read(&to).await.expect("read"), b"payload");
}

/// A stop during the copy: a truncated temporary file is never trusted and never kept.
#[tokio::test]
async fn a_leftover_temporary_copy_is_replaced() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("a.bin");
    let to = directory.path().join("b.bin");
    tokio::fs::write(&from, b"payload").await.expect("write");
    tokio::fs::write(move_temporary_of(&to), b"pay")
        .await
        .expect("stale");

    let placed = copy_verified(&from, &to).await.expect("copy");

    assert_eq!(placed.size_bytes, 7);
    assert_eq!(tokio::fs::read(&to).await.expect("read"), b"payload");
    assert!(!move_temporary_of(&to).exists());
}

#[tokio::test]
async fn a_different_file_under_the_target_name_is_never_touched() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("a.bin");
    let to = directory.path().join("b.bin");
    tokio::fs::write(&from, b"payload").await.expect("write");
    tokio::fs::write(&to, b"another").await.expect("write");

    let error = place_verified(&from, &to).await.expect_err("taken");

    assert!(matches!(error, VerifiedMoveError::TargetTaken(_)));
    assert_eq!(error.code(), "storage.move_target_taken");
    assert_eq!(tokio::fs::read(&from).await.expect("read"), b"payload");
    assert_eq!(tokio::fs::read(&to).await.expect("read"), b"another");
}

/// A copy that reads back differently is not put in place: the move fails with a code of its own,
/// the damaged copy goes and the original, by then the only good one, stays (RD-1620-19).
#[tokio::test]
async fn a_copy_that_reads_back_differently_is_discarded_and_the_original_stays() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("a.bin");
    let to = directory.path().join("b.bin");
    tokio::fs::write(&from, b"payload").await.expect("write");
    damage_copy_of(&from, move_temporary_of(&to));

    let error = copy_verified(&from, &to).await.expect_err("a wrong copy");

    assert!(matches!(&error, VerifiedMoveError::Mismatch(path) if path == &from));
    assert_eq!(error.code(), "storage.move_verification_failed");
    assert_eq!(tokio::fs::read(&from).await.expect("read"), b"payload");
    assert!(!to.exists(), "the damaged copy was put in place");
    assert!(!move_temporary_of(&to).exists());
}

#[tokio::test]
async fn a_failed_copy_keeps_the_original_and_leaves_no_temporary_file() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("missing.bin");
    let to = directory.path().join("b.bin");

    copy_verified(&from, &to)
        .await
        .expect_err("nothing to copy");

    assert!(!to.exists());
    assert!(!move_temporary_of(&to).exists());
}

#[tokio::test]
async fn releasing_a_renamed_file_does_nothing() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("gone.bin");
    release_source(
        &from,
        &PlacedCopy {
            size_bytes: 0,
            digest: None,
            source_remains: false,
            originals: Default::default(),
        },
    )
    .await
    .expect("nothing to release");
}

/// RD-1190-19: a link put under the temporary name between its removal and the copy is
/// refused, not written through — `tokio::fs::copy` followed it into any file the service
/// may write.
#[cfg(unix)]
#[tokio::test]
async fn a_link_under_the_temporary_name_is_not_written_through() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("archive.bin");
    std::fs::write(&from, b"archive").expect("write");
    let victim = directory.path().join("victim.txt");
    std::fs::write(&victim, b"untouched").expect("write");
    let temporary = move_temporary_of(&directory.path().join("target.bin"));
    std::os::unix::fs::symlink(&victim, &temporary).expect("link");

    let refused = super::copy_into_new(&from, &temporary)
        .await
        .expect_err("refused");
    assert_eq!(refused.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(&victim).expect("read"), b"untouched");
}

/// RD-1640-06: a folder copied to another drive has its name only once it is whole, and its
/// original goes only after that.
#[tokio::test]
async fn a_folder_is_copied_aside_whole_and_replaces_what_a_stop_left_there() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("Extras");
    std::fs::create_dir_all(from.join("sub")).expect("folder");
    std::fs::write(from.join("a.txt"), b"one").expect("write");
    std::fs::write(from.join("sub").join("b.txt"), b"three").expect("write");
    let aside = directory.path().join(".aside.rdmove");
    std::fs::create_dir(&aside).expect("what a stop left");
    std::fs::write(aside.join("half"), b"o").expect("write");

    let placed = copy_aside(&from, &aside).await.expect("copy");
    assert_eq!(placed.size_bytes, 8);
    assert!(placed.source_remains && from.join("a.txt").exists());
    assert!(!aside.join("half").exists(), "the stopped copy was kept");

    let to = directory.path().join("films");
    put_in_place(&aside, &to).await.expect("in place");
    release_source(&from, &placed).await.expect("release");
    assert!(!from.exists() && !aside.exists());
    assert_eq!(std::fs::read(to.join("a.txt")).expect("read"), b"one");
    let deep = to.join("sub").join("b.txt");
    assert_eq!(std::fs::read(deep).expect("read"), b"three");
}

/// A folder with one damaged copy in it is not used at all.
#[tokio::test]
async fn a_folder_whose_copy_reads_back_differently_is_discarded() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("Extras");
    std::fs::create_dir(&from).expect("folder");
    std::fs::write(from.join("a.txt"), b"one").expect("write");
    let aside = directory.path().join(".aside.rdmove");
    damage_copy_of(&from.join("a.txt"), aside.join("a.txt"));

    let error = copy_aside(&from, &aside).await.expect_err("a wrong copy");

    assert!(matches!(error, VerifiedMoveError::Mismatch(_)));
    assert!(!error.is_lasting(), "the next copy may be right");
    assert!(!aside.exists());
    assert_eq!(std::fs::read(from.join("a.txt")).expect("read"), b"one");
}

/// A target below the folder itself would make the copy endless, also on a second attempt.
#[tokio::test]
async fn a_folder_is_not_copied_into_itself() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("Extras");
    std::fs::create_dir_all(from.join("films")).expect("folder");
    let aside = from.join("films").join(".aside.rdmove");
    let error = copy_aside(&from, &aside).await.expect_err("refused");
    assert!(error.is_lasting());
    assert!(!aside.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_that_leads_nowhere_is_renamed_and_never_copied() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("link");
    std::os::unix::fs::symlink(directory.path().join("nowhere"), &from).expect("link");
    let aside = directory.path().join(".aside.rdmove");
    let error = copy_aside(&from, &aside).await.expect_err("nothing there");
    assert!(error.is_lasting());

    let to = directory.path().join("moved");
    let renamed = rename_into(&from, &to).await.expect("rename");
    assert!(renamed.is_some_and(|placed| !placed.source_remains));
    assert!(to.is_symlink() && !from.is_symlink());
    discard_aside(&to).await;
    assert!(!to.is_symlink(), "the link itself goes");
}

/// RD-1660-02: nor when its path does not show that the target lies in it. The copy found itself
/// again at every level, until the path was too long or the drive full.
#[cfg(unix)]
#[tokio::test]
async fn a_folder_is_not_copied_into_itself_by_another_path() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("Extras");
    std::fs::create_dir_all(from.join("films")).expect("folder");
    std::fs::write(from.join("film.mkv"), b"film").expect("write");
    let way = directory.path().join("way");
    std::os::unix::fs::symlink(&from, &way).expect("link");

    for to in [way.join("films").join("Extras"), way.join("Extras")] {
        let refused = copy_verified(&from, &to).await.expect_err("into itself");
        assert!(
            matches!(&refused, VerifiedMoveError::Io { source, .. }
                if source.kind() == std::io::ErrorKind::Unsupported),
            "it was begun: {refused}"
        );
        assert_eq!(std::fs::read_dir(&from).expect("list").count(), 2);
        let inside = std::fs::read_dir(from.join("films")).expect("list");
        assert_eq!(inside.count(), 0, "a part of the copy stayed");
    }
    assert_eq!(std::fs::read(from.join("film.mkv")).expect("read"), b"film");
}

/// The folder is in use while it is copied (RD-1640-06): what was added or changed in it after
/// its copy was made exists nowhere else, so only what was copied goes.
#[tokio::test]
async fn releasing_a_folder_spares_what_was_added_or_changed_during_the_copy() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("Extras");
    std::fs::create_dir_all(from.join("sub")).expect("folder");
    std::fs::create_dir(from.join("done")).expect("folder");
    for name in ["same.txt", "changed.txt", "sub/deep.txt", "done/same.txt"] {
        std::fs::write(from.join(name), b"copied").expect("write");
    }
    let to = directory.path().join("films");
    let placed = copy_aside(&from, &to).await.expect("copy");

    std::fs::write(from.join("changed.txt"), b"changed since").expect("change");
    std::fs::write(from.join("sub").join("new.txt"), b"new").expect("add");
    let released = release_source(&from, &placed).await;

    let read = |name: &str| std::fs::read(from.join(name)).ok();
    assert_eq!(read("changed.txt").as_deref(), Some(&b"changed since"[..]));
    assert_eq!(read("sub/new.txt").as_deref(), Some(&b"new"[..]));
    assert!(released.is_err(), "nobody hears that something stayed");
    for gone in ["same.txt", "sub/deep.txt", "done"] {
        assert!(!from.join(gone).exists(), "{gone} was copied and stayed");
    }
}

/// The same for a single file: the copy is of what it was.
#[tokio::test]
async fn releasing_a_file_spares_one_that_changed_after_its_copy() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("a.bin");
    let to = directory.path().join("b.bin");
    std::fs::write(&from, b"payload").expect("write");
    let placed = copy_verified(&from, &to).await.expect("copy");
    std::fs::write(&from, b"a longer payload").expect("change");
    assert!(release_source(&from, &placed).await.is_err());
    assert_eq!(std::fs::read(&from).expect("read"), b"a longer payload");
}

/// What changes while it is read is not taken for a copy of the file: alone it fails the copy,
/// and in a folder the others are carried without it.
#[tokio::test]
async fn a_file_that_changes_while_it_is_copied_is_not_carried() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("Extras");
    std::fs::create_dir(&from).expect("folder");
    let busy = from.join("busy.txt");
    std::fs::write(&busy, b"one").expect("write");
    change_during_copy(&busy);
    let aside = directory.path().join(".aside.rdmove");
    for original in [&busy, &from] {
        // The folder holds nothing else, so there is nothing to carry yet.
        std::fs::write(&busy, b"one").expect("write");
        let error = copy_aside(original, &aside).await.expect_err("changed");
        assert_eq!(error.code(), "storage.move_original_changed");
        assert!(!error.is_lasting() && !aside.exists());
    }

    std::fs::write(&busy, b"one").expect("write");
    std::fs::write(from.join("quiet.txt"), b"two").expect("write");
    let placed = copy_aside(&from, &aside).await.expect("the others");
    assert!(!aside.join("busy.txt").exists(), "it passes for the file");
    release_source(&from, &placed).await.expect_err("one stays");
    assert_eq!(std::fs::read(&busy).expect("read"), b"written to");
    assert!(aside.join("quiet.txt").exists() && !from.join("quiet.txt").exists());
}

/// RD-1640-10: a link to the original is not its copy, and the original by another path is not
/// one either. Removing it for that would leave nothing.
#[cfg(unix)]
#[tokio::test]
async fn an_original_is_never_removed_for_itself() {
    let directory = tempfile::tempdir().expect("tempdir");
    let folder = directory.path().join("folder");
    std::fs::create_dir(&folder).expect("folder");
    let from = folder.join("a.bin");
    std::fs::write(&from, b"payload").expect("write");
    let by_name = directory.path().join("a.bin");
    std::os::unix::fs::symlink(&from, &by_name).expect("link to the file");
    let other_way = directory.path().join("way");
    std::os::unix::fs::symlink(&folder, &other_way).expect("link to the folder");

    for to in [by_name, other_way.join("a.bin")] {
        let _ = verified_move_file(&from, &to).await;
        let left = std::fs::read(&from).expect("the only copy is gone");
        assert_eq!(left, b"payload", "for {}", to.display());
    }
}

/// A second name of the same bytes in another folder is a name of its own: there the original's
/// goes, as after any copy.
#[tokio::test]
async fn a_hard_link_in_another_folder_counts_as_a_copy() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("a.bin");
    std::fs::write(&from, b"payload").expect("write");
    let folder = directory.path().join("folder");
    std::fs::create_dir(&folder).expect("folder");
    let to = folder.join("a.bin");
    std::fs::hard_link(&from, &to).expect("hard link");

    verified_move_file(&from, &to).await.expect("move");
    assert!(!from.exists(), "the original stayed");
    assert_eq!(std::fs::read(&to).expect("read"), b"payload");
}

/// The same file asked for in other case is not its copy either.
#[cfg(windows)]
#[tokio::test]
async fn an_original_is_not_removed_for_its_name_in_other_case() {
    let directory = tempfile::tempdir().expect("tempdir");
    let from = directory.path().join("Release.bin");
    std::fs::write(&from, b"payload").expect("write");
    let _ = verified_move_file(&from, &directory.path().join("release.BIN")).await;
    let left = std::fs::read(&from).expect("the only copy is gone");
    assert_eq!(left, b"payload");
}
