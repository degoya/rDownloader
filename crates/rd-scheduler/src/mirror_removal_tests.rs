//! RD-1650-11: what removing or cancelling a row does to the mirrors waiting beside it.
//!
//! A group with a finished file wants no second copy: its waiting mirrors go with the finished
//! row, and none is woken when one of them goes alone. An unfinished one gives its turn to the next mirror, and only the row that had the turn does. The scheduler
//! is parked: a mirror that is woken stays `Queued`, so its state says whether it was.

use std::path::Path;

use rd_core::{DownloadFile, DownloadState};

use crate::{
    SchedulerConfig, SchedulerHandle,
    mirror_fallback_tests::{disk_full, enqueue_mirrors, state_of},
};

/// A scheduler that starts no download, over the database in `directory`.
async fn parked(directory: &Path) -> (SchedulerHandle, rd_db::Database) {
    let database = rd_db::Database::open(directory.join("mirrors.sqlite3"))
        .await
        .expect("database");
    let secrets = rd_secrets::SecretStore::open(directory.join("secrets"))
        .await
        .expect("secrets");
    let mut config = SchedulerConfig::for_directory(directory.join("downloads"));
    config.max_active_files = 0;
    let scheduler = SchedulerHandle::start(database.clone(), config, secrets, None, Vec::new())
        .await
        .expect("scheduler");
    (scheduler, database)
}

async fn finish(database: &rd_db::Database, file: &DownloadFile) {
    for state in [
        DownloadState::Downloading,
        DownloadState::Verifying,
        DownloadState::Completed,
    ] {
        database
            .transition_download(file.id, state)
            .await
            .expect("transition");
    }
}

/// A group of `members` whose first link finished.
async fn finished_group(
    directory: &Path,
    members: usize,
) -> (SchedulerHandle, rd_db::Database, Vec<DownloadFile>) {
    let (scheduler, database) = parked(directory).await;
    let files = enqueue_mirrors(&scheduler, directory, members).await;
    finish(&database, &files[0]).await;
    (scheduler, database, files)
}

async fn remove_together(scheduler: &SchedulerHandle, files: &[&DownloadFile]) {
    let ids: Vec<_> = files.iter().map(|file| file.id).collect();
    for answer in scheduler.remove_many(&ids).await {
        answer.expect("removed");
    }
}

async fn assert_states(database: &rd_db::Database, files: &[DownloadFile], state: DownloadState) {
    for file in files {
        assert_eq!(
            state_of(database, file).await.state,
            state,
            "{}",
            file.source
        );
    }
}

/// The owner's decision of 2026-12-23: the mirrors nobody needs any more go with the finished
/// file, in one step with one event, and the history keeps the one entry it had.
#[tokio::test]
async fn the_waiting_mirrors_go_with_the_finished_file() {
    for together in [false, true] {
        let directory = tempfile::tempdir().expect("temp");
        let (scheduler, database, files) = finished_group(directory.path(), 3).await;
        let package = files[0].package_id;
        let completed = rd_core::PackageState::Completed;
        database
            .set_package_state(package, completed, None, None, None)
            .await
            .expect("package completed");
        let before = history(&database).await;
        let mut events = database.subscribe();

        if together {
            remove_together(&scheduler, &[&files[0]]).await;
        } else {
            scheduler.remove(files[0].id).await.expect("remove");
        }

        assert!(database.list_downloads().await.expect("list").is_empty());
        assert!(database.get_package(package).await.expect("read").is_none());
        assert_eq!(history(&database).await, before);
        let told: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
        assert_eq!(told.len(), 1, "one step, one event: {told:?}");
        let payload = &told[0].payload;
        assert_eq!(payload["removed"], true);
        assert_eq!(payload["count"], 3);
        let ids: Vec<_> = files.iter().map(|file| file.id).collect();
        assert_eq!(payload["download_ids"], serde_json::json!(ids));
        assert_eq!(payload["removed_package_ids"], serde_json::json!([package]));
    }
}

async fn history(database: &rd_db::Database) -> serde_json::Value {
    let page = database
        .list_download_history(&rd_db::HistoryQuery::default())
        .await
        .expect("history");
    serde_json::to_value(page.entries).expect("json")
}

/// A link that was given up or cancelled is of no use beside a finished file either; one that a
/// person paused is that person's.
#[tokio::test]
async fn a_failed_and_a_cancelled_mirror_go_too_and_a_paused_one_stays() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = parked(directory.path()).await;
    let files = enqueue_mirrors(&scheduler, directory.path(), 4).await;
    let gone = rd_core::Failure::new(rd_core::FailureKind::Offline, "no route to host");
    crate::failures::record_error(&scheduler, &files[0], gone)
        .await
        .expect("handed over");
    assert_states(&database, &files[1..2], DownloadState::Queued).await;
    scheduler.cancel(files[2].id).await.expect("cancel");
    for state in [DownloadState::Queued, DownloadState::Paused] {
        database
            .transition_download(files[3].id, state)
            .await
            .expect("paused");
    }
    database
        .transition_download(files[1].id, DownloadState::Resolving)
        .await
        .expect("resolving");
    finish(&database, &files[1]).await;
    let package = database
        .get_package(files[0].package_id)
        .await
        .expect("read")
        .expect("package");
    let staging = Path::new(&package.destination).join(".rdownloader");
    std::fs::create_dir_all(&staging).expect("staging");
    let part = staging.join(format!("{}.part", files[2].id));
    std::fs::write(&part, b"partial").expect("part");

    scheduler.remove(files[1].id).await.expect("remove");

    let left = database.list_downloads().await.expect("list");
    assert_eq!(
        left.iter().map(|file| file.id).collect::<Vec<_>>(),
        [files[3].id]
    );
    assert_states(&database, &files[3..], DownloadState::Paused).await;
    assert!(!part.exists(), "the partial data of a mirror goes with it");
}

/// The other mirror waits for the turn of a link that went: a stop right after the removal, before
/// the next one is queued, is repaired by the start that follows.
#[tokio::test]
async fn a_stop_after_an_unfinished_file_was_removed_is_repaired_by_the_next_start() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = parked(directory.path()).await;
    let files = enqueue_mirrors(&scheduler, directory.path(), 3).await;
    // The store's half of the removal alone: what a stop in between leaves.
    database
        .delete_download(files[0].id)
        .await
        .expect("the row goes");
    drop(scheduler);
    drop(database);

    let (_restarted, reopened) = parked(directory.path()).await;

    assert_states(&reopened, &files[1..2], DownloadState::Queued).await;
    assert_states(&reopened, &files[2..], DownloadState::Skipped).await;
}

#[tokio::test]
async fn removing_a_waiting_mirror_of_a_finished_group_wakes_no_other() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database, files) = finished_group(directory.path(), 4).await;

    scheduler.remove(files[1].id).await.expect("remove");
    scheduler.cancel(files[2].id).await.expect("cancel");

    assert_states(&database, &files[..1], DownloadState::Completed).await;
    assert_states(&database, &files[3..], DownloadState::Skipped).await;
}

/// A mirror asked for along with its finished file is answered as removed, and the one that was
/// not asked for goes all the same.
#[tokio::test]
async fn a_finished_file_and_its_mirror_asked_for_together_both_go() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database, files) = finished_group(directory.path(), 3).await;

    remove_together(&scheduler, &[&files[0], &files[1]]).await;
    assert!(database.list_downloads().await.expect("list").is_empty());
}

/// A link that waits for its retry and the one that finished beside it go in one step.
#[tokio::test]
async fn an_unfinished_row_removed_with_the_finished_one_wakes_no_mirror() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = parked(directory.path()).await;
    let files = enqueue_mirrors(&scheduler, directory.path(), 3).await;
    crate::failures::record_error(&scheduler, &files[0], disk_full())
        .await
        .expect("record");
    for state in [DownloadState::Queued, DownloadState::Resolving] {
        database
            .transition_download(files[1].id, state)
            .await
            .expect("on its way");
    }
    finish(&database, &files[1]).await;

    remove_together(&scheduler, &[&files[0], &files[1]]).await;

    assert!(database.list_downloads().await.expect("list").is_empty());
}

#[tokio::test]
async fn removing_an_unfinished_file_gives_the_turn_to_the_next_mirror() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = parked(directory.path()).await;
    let files = enqueue_mirrors(&scheduler, directory.path(), 3).await;

    scheduler.remove(files[0].id).await.expect("remove");

    assert_states(&database, &files[1..2], DownloadState::Queued).await;
    assert_states(&database, &files[2..], DownloadState::Skipped).await;
}

/// One turn is free, however many rows go with the one that had it.
#[tokio::test]
async fn removing_several_unfinished_files_gives_the_turn_to_one_mirror() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = parked(directory.path()).await;
    let files = enqueue_mirrors(&scheduler, directory.path(), 4).await;

    remove_together(&scheduler, &[&files[0], &files[1]]).await;

    assert_states(&database, &files[2..3], DownloadState::Queued).await;
    assert_states(&database, &files[3..], DownloadState::Skipped).await;
}

#[tokio::test]
async fn a_cancelled_file_gives_its_turn_away_once() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database) = parked(directory.path()).await;
    let files = enqueue_mirrors(&scheduler, directory.path(), 3).await;

    scheduler.cancel(files[0].id).await.expect("cancel");
    assert_states(&database, &files[1..2], DownloadState::Queued).await;

    scheduler.remove(files[0].id).await.expect("remove");
    assert_states(&database, &files[1..2], DownloadState::Queued).await;
    assert_states(&database, &files[2..], DownloadState::Skipped).await;
}

/// Two packages, whose groups carry the same name: the finished one goes whole, and of the other
/// only the link that had the turn.
#[tokio::test]
async fn a_finished_package_removed_whole_does_not_hold_another_group_back() {
    let directory = tempfile::tempdir().expect("temp");
    let (scheduler, database, finished) = finished_group(directory.path(), 2).await;
    let waiting = enqueue_mirrors(&scheduler, directory.path(), 2).await;

    remove_together(&scheduler, &[&finished[0], &finished[1], &waiting[0]]).await;

    let left = database.list_downloads().await.expect("list");
    assert_eq!(
        left.iter().map(|file| file.id).collect::<Vec<_>>(),
        [waiting[1].id]
    );
    assert_states(&database, &waiting[1..], DownloadState::Queued).await;
}
