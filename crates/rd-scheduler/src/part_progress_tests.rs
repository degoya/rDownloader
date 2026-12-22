//! RD-1620-07 — a transfer continues only behind bytes that are really in its `.part`.

use std::{path::Path, sync::atomic::Ordering};

use rd_core::{DownloadState, Failure, FailureKind};

use crate::{
    common::row,
    part_progress::settle_part,
    pattern_server::{HALF, PatternServer, assert_intact, half_loaded, package, scheduler, until},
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
