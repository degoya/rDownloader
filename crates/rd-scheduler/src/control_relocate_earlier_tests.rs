//! RD-1660-10 — what lies where a move to another drive goes is taken for the copy of an earlier
//! pass only when there was one, and never when it is another package's.
//!
//! `/dev/shm` is a file system of its own on every Linux, so the move copies as it does between
//! two disks. The stop itself is in the crash cases (`tests/crash_restart/other_drive.rs`).

use std::path::Path;

use rd_core::DownloadFile;

use super::{
    leftovers_tests::{finished, point_at},
    same_folder_tests::names,
};
use crate::{SchedulerHandle, pattern_server::scheduler};

/// Carries the package of `file` to `to`; `resumed` as an earlier pass had begun to.
async fn carry(scheduler: &SchedulerHandle, file: &DownloadFile, to: &Path, resumed: bool) {
    point_at(scheduler, file, to).await;
    if resumed {
        let target = to.to_string_lossy().into_owned();
        scheduler
            .database
            .record_package_move_target(file.package_id, target)
            .await
            .expect("on record");
    }
    scheduler
        .relocate_package(file.package_id)
        .await
        .expect("the move");
    let recorded = scheduler
        .database
        .package_previous_destination(file.package_id)
        .await;
    assert_eq!(recorded.expect("read"), None, "still outstanding");
}

#[tokio::test]
async fn an_equal_file_or_folder_of_another_package_is_no_copy() {
    let here = tempfile::tempdir().expect("temp");
    let there = tempfile::tempdir_in("/dev/shm").expect("the second file system");
    let (scheduler, _database) = scheduler(here.path()).await;
    // The moves run when this test asks for them, and not at the end of a package.
    scheduler.shutdown.cancel();
    tokio::task::yield_now().await;
    let (_, theirs) = finished(&scheduler, there.path(), "second.bin").await;

    let (first, folder) = finished(&scheduler, here.path(), "first.bin").await;
    std::fs::write(folder.join("second.bin"), "second.bin").expect("an equal file");
    carry(&scheduler, &first, &theirs, true).await;
    assert_eq!(
        names(&theirs),
        ["first.bin", "second (1).bin", "second.bin"]
    );

    // Now the folder of the other package is what the leftover is equal to.
    let around = theirs.parent().expect("the folder around").to_path_buf();
    let (third, folder) = finished(&scheduler, here.path(), "third.bin").await;
    std::fs::create_dir(folder.join("release")).expect("folder");
    for name in names(&theirs) {
        std::fs::copy(theirs.join(&name), folder.join("release").join(&name)).expect("copy");
    }
    carry(&scheduler, &third, &around, true).await;
    assert_eq!(names(&around), ["release", "release (1)", "third.bin"]);
    assert_eq!(names(&theirs).len(), 3);
}

/// Without an earlier pass there is no copy of it, whatever is equal there.
#[tokio::test]
async fn an_equal_file_is_no_copy_before_the_first_pass() {
    let here = tempfile::tempdir().expect("temp");
    let there = tempfile::tempdir_in("/dev/shm").expect("the second file system");
    let (scheduler, _database) = scheduler(here.path()).await;
    scheduler.shutdown.cancel();
    tokio::task::yield_now().await;
    let (file, folder) = finished(&scheduler, here.path(), "first.bin").await;
    std::fs::write(folder.join("notes.txt"), "notes").expect("leftover");
    std::fs::write(there.path().join("notes.txt"), "notes").expect("a person's");

    carry(&scheduler, &file, there.path(), false).await;

    assert_eq!(
        names(there.path()),
        ["first.bin", "notes (1).txt", "notes.txt"]
    );
}
