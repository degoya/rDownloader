//! RD-1620-07 — a transfer continues only behind bytes that are really in its `.part`.

use std::{path::Path, sync::atomic::Ordering};

use rd_core::{DownloadState, Failure, FailureKind};

use crate::{
    common::row,
    part_progress::settle_part,
    pattern_server::{
        HALF, PatternServer, SIZE, assert_intact, half_loaded, package, scheduler, until,
    },
};

/// The first mirror is half loaded, fails and hands over; the second fails too. Retried, the
/// first one's file is whole.
#[tokio::test]
async fn a_mirror_retried_after_it_handed_over_is_fetched_whole() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let (first, second) = (PatternServer::start().await, PatternServer::start().await);
    second.gone.store(true, Ordering::SeqCst);
    let links = [first.link("release.bin"), second.link("release.bin")];
    let (files, folder) = package(&scheduler, directory.path(), &links).await;
    let part = half_loaded(&database, &files[0], &folder, &first.payload).await;

    let offline = Failure::new(FailureKind::Offline, "no route to host");
    crate::failures::record_error(&scheduler, &files[0], offline)
        .await
        .expect("hand over");
    assert!(!part.exists(), "the given-up mirror's bytes are gone");
    let transfer = database.load_transfer(files[0].id).await.expect("transfer");
    assert!(
        transfer.chunks.iter().all(|chunk| chunk.committed == 0),
        "the row still counts on them: {:?}",
        transfer.chunks
    );
    until_failed(&database, files[1].id).await;

    scheduler.resume(files[0].id).await.expect("retry");
    until(&database, files[0].id, DownloadState::Completed).await;
    assert_intact(&first, &folder.join("release.bin")).await;
}

async fn until_failed(database: &rd_db::Database, id: rd_core::DownloadId) {
    for _ in 0..200 {
        if row(database, id).await.state == DownloadState::Failed {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the second mirror never failed");
}

/// Somebody deleted the `.part` of a paused download.
#[tokio::test]
async fn a_download_whose_part_file_was_deleted_by_hand_starts_from_zero() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let server = PatternServer::start().await;
    let (files, folder) =
        package(&scheduler, directory.path(), &[server.link("release.bin")]).await;
    let part = half_loaded(&database, &files[0], &folder, &server.payload).await;
    tokio::fs::remove_file(&part).await.expect("delete");

    scheduler.resume(files[0].id).await.expect("resume");
    until(&database, files[0].id, DownloadState::Completed).await;
    assert_intact(&server, &folder.join("release.bin")).await;
}

/// The other side: a `.part` that is there is continued, not fetched again.
#[tokio::test]
async fn a_download_with_its_part_file_continues_where_it_stopped() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let server = PatternServer::start().await;
    let (files, folder) =
        package(&scheduler, directory.path(), &[server.link("release.bin")]).await;
    half_loaded(&database, &files[0], &folder, &server.payload).await;

    scheduler.resume(files[0].id).await.expect("resume");
    until(&database, files[0].id, DownloadState::Completed).await;
    assert_intact(&server, &folder.join("release.bin")).await;
    assert_eq!(server.starts().last(), Some(&HALF), "{:?}", server.starts());
}

/// What the check makes of each state of the `.part`.
#[tokio::test]
async fn the_recorded_progress_is_held_against_the_part_file() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let link: url::Url = "https://example.invalid/release.bin".parse().expect("url");
    let (files, folder) = package(&scheduler, directory.path(), &[link]).await;
    let file = &files[0];
    let settle = |part: &Path| {
        let (scheduler, part) = (scheduler.clone(), part.to_path_buf());
        async move { settle_part(&scheduler, file, &part).await.expect("settled") }
    };
    let part = half_loaded(&database, file, &folder, b"twelve bytes").await;
    assert!(!settle(&part).await, "a whole one is continued");
    assert!(part.exists());

    tokio::fs::write(&part, b"five!").await.expect("cut");
    assert!(settle(&part).await, "one that lost its tail starts over");
    assert!(!part.exists(), "and what is left of it goes");
    assert_eq!(row(&database, file.id).await.committed_bytes.get(), 0);

    // A stop between the reset of the rows and the deletion leaves this.
    tokio::fs::write(&part, b"nothing counts on this")
        .await
        .expect("leftover");
    assert!(!settle(&part).await, "nothing was given up");
    assert!(!part.exists(), "a file from zero starts without it");
}

/// How far the first attempt gets on the drive, and how far the next one while it is gone.
const ON_THE_DRIVE: usize = SIZE / 4;
const WITHOUT_IT: usize = SIZE / 4 * 3;

/// Starts `file`, whose server holds back everything from `offset` on, and waits until the
/// bytes before it are in `part`.
async fn load_up_to(
    scheduler: &crate::SchedulerHandle,
    server: &PatternServer,
    file: rd_core::DownloadId,
    part: &Path,
    offset: usize,
) {
    server.stall_at.store(offset as u64, Ordering::SeqCst);
    scheduler.resume(file).await.expect("start");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let bytes = tokio::fs::read(part).await.unwrap_or_default();
        if bytes.get(offset - 1).is_some_and(|byte| *byte != 0) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{offset} not loaded"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

async fn move_folder(from: &Path, to: &Path) {
    tokio::fs::rename(from, to).await.expect("move the folder");
}

/// The target drive goes while a download is paused, the download starts over on the disk below
/// the mount point, and the drive comes back with the `.part` of the first attempt: as long as
/// the file, with less in it than the recorded progress says (RD-1630-04).
#[tokio::test]
async fn an_older_part_on_a_drive_that_comes_back_is_not_continued() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let server = PatternServer::start().await;
    let (files, folder) =
        package(&scheduler, directory.path(), &[server.link("release.bin")]).await;
    let id = files[0].id;
    let part = folder.join(".rdownloader").join(format!("{id}.part"));
    let mounted = directory.path().join("storage");
    let elsewhere = directory.path().join("elsewhere");

    for progress in [ON_THE_DRIVE, WITHOUT_IT] {
        load_up_to(&scheduler, &server, id, &part, progress).await;
        scheduler.pause(id).await.expect("pause");
        until(&database, id, DownloadState::Paused).await;
        if progress == ON_THE_DRIVE {
            move_folder(&mounted, &elsewhere).await;
        }
    }
    move_folder(&mounted, &directory.path().join("beneath")).await;
    move_folder(&elsewhere, &mounted).await;

    server.stall_at.store(u64::MAX, Ordering::SeqCst);
    scheduler.resume(id).await.expect("resume");
    until(&database, id, DownloadState::Completed).await;
    assert_intact(&server, &folder.join("release.bin")).await;
}

/// The same, with the drive back while the second attempt is still writing below the mount
/// point: what lies under the part's name is then not the file that was written. Unix only,
/// where a folder with an open file in it can be moved.
#[cfg(unix)]
#[tokio::test]
async fn a_drive_that_comes_back_during_the_transfer_leaves_no_file_with_holes() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = scheduler(directory.path()).await;
    let server = PatternServer::start().await;
    let (files, folder) =
        package(&scheduler, directory.path(), &[server.link("release.bin")]).await;
    let id = files[0].id;
    let part = folder.join(".rdownloader").join(format!("{id}.part"));
    let mounted = directory.path().join("storage");
    let elsewhere = directory.path().join("elsewhere");

    load_up_to(&scheduler, &server, id, &part, ON_THE_DRIVE).await;
    scheduler.pause(id).await.expect("pause");
    until(&database, id, DownloadState::Paused).await;
    move_folder(&mounted, &elsewhere).await;
    load_up_to(&scheduler, &server, id, &part, WITHOUT_IT).await;
    move_folder(&mounted, &directory.path().join("beneath")).await;
    move_folder(&elsewhere, &mounted).await;
    server.stall_at.store(u64::MAX, Ordering::SeqCst);

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        match row(&database, id).await.state {
            DownloadState::Completed => break,
            // Failures are final here; the next attempt is the person's.
            DownloadState::Failed => {
                scheduler.resume(id).await.expect("retry");
                until(&database, id, DownloadState::Completed).await;
                break;
            }
            _ => assert!(tokio::time::Instant::now() < deadline, "it never ended"),
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_intact(&server, &folder.join("release.bin")).await;
}
