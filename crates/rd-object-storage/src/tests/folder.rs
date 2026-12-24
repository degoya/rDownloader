//! One folder of a bucket as a plain file store (RD-160-02), against memory: put, list, get and
//! delete, the multipart upload that continues after a failed part, and the folder as the only
//! thing a name can reach.

use object_store::{GetOptions, ObjectStore, path::Path};
use tokio_util::sync::CancellationToken;

use super::{Harness, MIB, lock, payload};
use crate::{FOLDER_NAME_INVALID, FOLDER_PROFILE_MISSING, ObjectFolder};

async fn folder(harness: &Harness) -> ObjectFolder {
    let profile = harness.profile().await;
    harness
        .service
        .open_folder(&profile.id.to_string(), "media-bucket/backups")
        .await
        .expect("database")
        .expect("folder")
}

async fn local_file(harness: &Harness, name: &str, length: usize) -> std::path::PathBuf {
    let path = harness.directory.path().join(name);
    tokio::fs::write(&path, payload(length))
        .await
        .expect("file");
    path
}

async fn put(folder: &ObjectFolder, name: &str, local: &std::path::Path) -> Result<u64, String> {
    folder
        .put_file(
            name,
            local,
            &format!("backup:{name}"),
            &rd_limits::ScopedLimiter::unlimited(),
            &CancellationToken::new(),
        )
        .await
        .expect("database")
        .map_err(|failure| failure.message)
}

#[tokio::test]
async fn a_file_goes_up_is_listed_comes_back_and_is_deleted() {
    let harness = Harness::start().await;
    let folder = folder(&harness).await;
    assert_eq!(folder.describe(), "media-bucket/backups");
    let local = local_file(&harness, "archive.rdbackup", 4096).await;
    assert_eq!(put(&folder, "a.rdbackup", &local).await, Ok(4096));
    // The local file stays where it was.
    assert!(local.exists());
    assert_eq!(
        folder.size_of("a.rdbackup").await.expect("head"),
        Some(4096)
    );
    let listed = folder.list().await.expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "a.rdbackup");
    assert_eq!(listed[0].size, 4096);

    let back = harness.directory.path().join("back.rdbackup");
    let written = folder
        .get_file("a.rdbackup", &back)
        .await
        .expect("disk")
        .expect("get");
    assert_eq!(written, 4096);
    assert_eq!(std::fs::read(&back).expect("read"), payload(4096));

    assert!(folder.delete("a.rdbackup").await.expect("delete"));
    assert!(!folder.delete("a.rdbackup").await.expect("delete again"));
    assert!(folder.list().await.expect("list").is_empty());
    let missing = folder
        .get_file("a.rdbackup", &harness.directory.path().join("missing"))
        .await
        .expect("disk")
        .expect_err("gone");
    assert_eq!(missing.code.as_deref(), Some(crate::error::NOT_FOUND));
}

/// RD-1650-03: a file the disk did not take is the disk's error, never a count of bytes written.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_file_the_disk_did_not_take_is_an_error() {
    if rd_testkit::full_disk::in_own_process(
        "tests::folder::a_file_the_disk_did_not_take_is_an_error",
    ) {
        return;
    }
    let harness = Harness::start().await;
    let folder = folder(&harness).await;
    let local = local_file(&harness, "archive.rdbackup", 4096).await;
    assert_eq!(put(&folder, "a.rdbackup", &local).await, Ok(4096));
    rd_testkit::full_disk::files_end_at(0);
    folder
        .get_file("a.rdbackup", &harness.directory.path().join("back"))
        .await
        .expect_err("the bytes never reached the disk");
}

/// RD-1650-18: a file the disk stopped taking goes away again, so the next fetch to the same
/// place works. The limit on file sizes has to be there before the process starts, so the test
/// runs once more in a process of its own; everything but the large object stays far below it.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_file_that_could_not_be_written_makes_room_for_the_next_fetch() {
    const CHILD: &str = "RD_TEST_LIMITED_FILES";
    if std::env::var_os(CHILD).is_none() {
        // 16 MiB in blocks of 512 bytes, 32 MiB where the shell counts in KiB. Ignored, the
        // signal leaves the write past the limit an error.
        let output = std::process::Command::new("sh")
            .args(["-c", "trap '' XFSZ; ulimit -f 32768; exec \"$0\" \"$@\""])
            .arg(std::env::current_exe().expect("test binary"))
            .args([
                "tests::folder::a_file_that_could_not_be_written_makes_room_for_the_next_fetch",
                "--exact",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .expect("start the test binary again");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let harness = Harness::start().await;
    let folder = folder(&harness).await;
    harness
        .put("backups/large.rdbackup", payload(40 * MIB))
        .await;
    harness.put("backups/small.rdbackup", payload(4096)).await;
    let local = harness.directory.path().join("back.rdbackup");
    folder
        .get_file("large.rdbackup", &local)
        .await
        .expect_err("the disk did not take the file");
    assert!(!local.exists(), "the file begun is still there");
    let written = folder
        .get_file("small.rdbackup", &local)
        .await
        .expect("disk")
        .expect("get");
    assert_eq!(written, 4096);
    assert_eq!(std::fs::read(&local).expect("read"), payload(4096));
}

/// RD-1650-18: only a file the call itself began is removed, never one that was there before.
#[tokio::test]
async fn a_file_that_was_there_before_is_left_alone() {
    let harness = Harness::start().await;
    let folder = folder(&harness).await;
    harness.put("backups/a.rdbackup", payload(4096)).await;
    let local = harness.directory.path().join("mine.rdbackup");
    std::fs::write(&local, b"mine").expect("file");
    folder
        .get_file("a.rdbackup", &local)
        .await
        .expect_err("the place is taken");
    assert_eq!(std::fs::read(&local).expect("read"), b"mine");
}

#[tokio::test]
async fn a_large_file_continues_at_its_first_missing_part() {
    let harness = Harness::start().await;
    let folder = folder(&harness).await;
    let local = local_file(&harness, "big.rdbackup", 40 * MIB).await;
    *lock(&harness.parts.fail_part) = Some(1);
    assert!(put(&folder, "big.rdbackup", &local).await.is_err());
    // Nothing is visible under the name while the upload is unfinished.
    assert_eq!(folder.size_of("big.rdbackup").await.expect("head"), None);

    assert_eq!(
        put(&folder, "big.rdbackup", &local).await,
        Ok(40 * MIB as u64)
    );
    // Part 0 went up once.
    assert_eq!(*lock(&harness.parts.sent), vec![0, 1, 2]);
    let stored = harness
        .memory
        .get_opts(&Path::from("backups/big.rdbackup"), GetOptions::default())
        .await
        .expect("object")
        .bytes()
        .await
        .expect("bytes");
    assert_eq!(stored.len(), 40 * MIB);
    assert!(
        harness
            .database
            .object_uploads(None, None)
            .await
            .expect("records")
            .is_empty()
    );
}

#[tokio::test]
async fn a_name_reaches_only_the_folder() {
    let harness = Harness::start().await;
    let folder = folder(&harness).await;
    harness
        .put("backups/deeper/other.rdbackup", payload(10))
        .await;
    harness.put("elsewhere.rdbackup", payload(10)).await;
    // Neither the deeper key nor the one beside the folder is part of it.
    assert!(folder.list().await.expect("list").is_empty());
    for name in ["../elsewhere.rdbackup", "deeper/other.rdbackup", "", ".."] {
        let refused = folder.delete(name).await.expect_err(name);
        assert_eq!(refused.code.as_deref(), Some(FOLDER_NAME_INVALID), "{name}");
    }
    let unknown = harness
        .service
        .open_folder("not-a-profile", "media-bucket")
        .await
        .expect("database")
        .expect_err("no profile");
    assert_eq!(unknown.code.as_deref(), Some(FOLDER_PROFILE_MISSING));
}

/// RD-1650-22: the folders an upload may not take. A bucket has none, only keys with slashes.
#[tokio::test]
async fn the_folders_below_a_destination_are_listed_whatever_profile_asks() {
    use rd_extract::ObjectUploader as _;

    let harness = Harness::start().await;
    for key in [
        "films/Release/film.mkv",
        "films/Release/Extras/a.srt",
        "films/other/b.bin",
        "films/loose.bin",
        "elsewhere/c.bin",
    ] {
        harness.put(key, vec![1]).await;
    }
    let profile = harness.profile().await.id.to_string();
    let service = &harness.service;
    let folders = async |destination: &str| {
        let listed = service.folders(&profile, destination).await;
        listed.expect("database").expect("listing")
    };
    assert_eq!(
        folders("media-bucket/films/").await,
        ["Release", "other"],
        "neither a file nor a deeper folder"
    );
    // The profile's own bucket, from its top.
    assert_eq!(folders("").await, ["elsewhere", "films"]);
    assert!(folders("media-bucket/new").await.is_empty());

    let place = async |destination: &str| {
        let place = service.place(&profile, destination).await;
        place.expect("database").expect("place")
    };
    assert_eq!(place("").await, place("media-bucket").await);
    assert_eq!(
        place("media-bucket/films/").await,
        "s3:http://127.0.0.1:9:/media-bucket/films"
    );

    // Whoever cannot be asked holds something, as far as anyone knows.
    let unknown = service.folders("no profile", "media-bucket/films").await;
    assert!(unknown.expect("database").is_err());
}
