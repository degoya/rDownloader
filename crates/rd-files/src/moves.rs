//! Moving a file between directories that may live on different storage roots.

use std::{io::ErrorKind, path::Path};

use anyhow::{Context, Result};

/// Moves `from` to `to`, falling back to copy-and-remove across filesystem boundaries.
///
/// `rename` refuses a cross-device move with `EXDEV`, and two storage roots are routinely two
/// disks — a category that lives on the NAS and one that lives on the local SSD. The caller is
/// responsible for creating the target directory.
pub async fn move_file(from: &Path, to: &Path) -> Result<()> {
    match tokio::fs::rename(from, to).await {
        Ok(()) => Ok(()),
        Err(error) if is_cross_device(&error) => copy_and_remove(from, to).await,
        Err(error) => {
            Err(error).with_context(|| format!("move {} to {}", from.display(), to.display()))
        }
    }
}

/// Moves a directory with its whole subtree, falling back to a verified copy across devices.
///
/// Same contract as [`move_file`]: the caller creates the parent of `to`, and a cross-device
/// move copies before it removes, so a failure leaves the source intact.
pub async fn move_directory(from: &Path, to: &Path) -> Result<()> {
    move_file(from, to).await
}

/// The cross-device fallback, for a file and for a folder.
///
/// A failed copy leaves nothing behind, and the source is dropped only when its copy is complete
/// and proven, and only as far as it is what was copied (RD-1640-06). A drive that is mounted twice
/// answers a rename as two drives do; what is at `to` by the other way already stays (RD-1640-10).
async fn copy_and_remove(from: &Path, to: &Path) -> Result<()> {
    if crate::same_place::is_name_of(to, from).await? {
        return Ok(());
    }
    let placed = crate::copy_verified(from, to).await?;
    Ok(crate::release_source(from, &placed).await?)
}

/// `rename` across filesystems: `EXDEV` on Unix, `ERROR_NOT_SAME_DEVICE` on Windows.
///
/// `ErrorKind::CrossesDevices` covers both, but only where the standard library recognises the
/// raw code; the numeric fallback keeps the detection working if it does not.
///
/// The fallback is per platform on purpose. The two numbers are not a shared vocabulary: 18 is
/// `EXDEV` on Unix and `ERROR_NO_MORE_FILES` on Windows, 17 is `ERROR_NOT_SAME_DEVICE` on
/// Windows and `EEXIST` on Unix. Accepting both everywhere meant a Unix `rename` refused with
/// `EEXIST` fell into the copy-then-delete path, which merges a directory into an existing one
/// and then removes the source — a destructive answer to an error that is not cross-device.
pub(crate) fn is_cross_device(error: &std::io::Error) -> bool {
    #[cfg(unix)]
    const RAW_CROSS_DEVICE: i32 = 18; // EXDEV
    #[cfg(windows)]
    const RAW_CROSS_DEVICE: i32 = 17; // ERROR_NOT_SAME_DEVICE

    if error.kind() == ErrorKind::CrossesDevices {
        return true;
    }
    #[cfg(any(unix, windows))]
    {
        error.raw_os_error() == Some(RAW_CROSS_DEVICE)
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;

    use super::{copy_and_remove, is_cross_device, move_file};

    #[tokio::test]
    async fn a_move_within_one_filesystem_carries_the_content_over() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("file.bin");
        let target = temporary.path().join("moved.bin");
        tokio::fs::write(&source, b"payload").await.expect("write");

        move_file(&source, &target).await.expect("move");

        assert!(!source.exists(), "the source is gone after a move");
        assert_eq!(
            tokio::fs::read(&target).await.expect("read"),
            b"payload",
            "the content arrives unchanged"
        );
    }

    #[tokio::test]
    async fn the_cross_device_fallback_copies_before_it_removes() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("file.bin");
        let target = temporary.path().join("copied.bin");
        tokio::fs::write(&source, b"payload").await.expect("write");

        copy_and_remove(&source, &target).await.expect("fallback");

        assert!(!source.exists(), "the source is removed once copied");
        assert_eq!(
            tokio::fs::read(&target).await.expect("read"),
            b"payload",
            "the copy holds the original content"
        );
    }

    #[tokio::test]
    async fn a_failed_copy_keeps_the_source_and_leaves_no_partial_target() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("missing.bin");
        let target = temporary.path().join("target.bin");

        copy_and_remove(&source, &target)
            .await
            .expect_err("copying a file that is not there must fail");

        assert!(!target.exists(), "no partial target survives a failed copy");
    }

    /// The former fallback for a folder removed all of it, whatever was in it by then.
    #[tokio::test]
    async fn the_cross_device_fallback_carries_a_whole_folder() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let source = temporary.path().join("release");
        let target = temporary.path().join("copy");
        std::fs::create_dir_all(source.join("sub")).expect("tree");
        std::fs::write(source.join("a.rar"), b"one").expect("write");
        std::fs::write(source.join("sub").join("b.nfo"), b"two").expect("write");

        copy_and_remove(&source, &target).await.expect("fallback");

        assert!(!source.exists(), "the source is removed once copied");
        assert_eq!(std::fs::read(target.join("a.rar")).expect("read"), b"one");
        assert_eq!(
            std::fs::read(target.join("sub").join("b.nfo")).expect("read"),
            b"two"
        );
    }

    /// The raw fallback is the platform's own code, never the other platform's.
    ///
    /// This test used to accept 17 and 18 everywhere. On Unix 17 is `EEXIST`, so a `rename`
    /// refused because the target already exists was read as cross-device and answered with
    /// copy-then-`remove_dir_all(source)` — a destructive fallback for an error that is not
    /// cross-device at all.
    #[test]
    fn only_this_platforms_cross_device_code_triggers_the_fallback() {
        #[cfg(unix)]
        {
            assert!(is_cross_device(&std::io::Error::from_raw_os_error(18)));
            assert!(
                !is_cross_device(&std::io::Error::from_raw_os_error(17)),
                "EEXIST is not a cross-device rename"
            );
        }
        #[cfg(windows)]
        {
            assert!(is_cross_device(&std::io::Error::from_raw_os_error(17)));
            assert!(
                !is_cross_device(&std::io::Error::from_raw_os_error(18)),
                "ERROR_NO_MORE_FILES is not a cross-device rename"
            );
        }
        assert!(!is_cross_device(&std::io::Error::from(ErrorKind::NotFound)));
        assert!(!is_cross_device(&std::io::Error::from(
            ErrorKind::PermissionDenied
        )));
    }
}
