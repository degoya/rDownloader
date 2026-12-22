//! The verified move against a real disk (RD-150-02, RD-1560-25).

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

use super::{
    PlacedCopy, VerifiedMoveError, copy_verified, move_temporary_of, place_verified,
    release_source, verified_move_file,
};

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
    if let Some(copy) = damaged {
        damage(&copy);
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
