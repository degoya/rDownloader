//! Every way out of a backup run ends its row (RD-1650-19): only one run is `running` at a
//! time, so a row nobody ends would keep every later backup out until the service restarts.

use std::time::Duration;

use axum::http::StatusCode;
use serde_json::json;

use super::{add_folder, finished};
use crate::common::{self, Harness};

/// The database beside the service's own connections.
async fn beside(harness: &Harness) -> sqlx::SqlitePool {
    sqlx::SqlitePool::connect(&format!("sqlite://{}", harness.database_path.display()))
        .await
        .expect("pool")
}

async fn run(pool: &sqlx::SqlitePool, statement: &'static str) {
    sqlx::query(statement).execute(pool).await.expect(statement);
}

/// Starts backups until one is taken, and answers how it ended.
async fn next_backup(harness: &Harness) -> rd_db::BackupRun {
    let id = common::eventually(
        Duration::from_secs(60),
        "the next backup to be taken",
        || async {
            let (status, run) =
                common::post_json(&harness.router, "/api/v1/backups/runs", json!({})).await;
            (status == StatusCode::ACCEPTED).then(|| run["id"].as_str().expect("run id").to_owned())
        },
    )
    .await;
    finished(harness, &id).await
}

#[tokio::test]
async fn a_run_that_fails_right_after_its_row_was_made_is_over() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    add_folder(&harness, &directory.path().join("nas")).await;
    let pool = beside(&harness).await;
    run(
        &pool,
        "CREATE TRIGGER refuse_destinations BEFORE INSERT ON backup_run_destinations \
         BEGIN SELECT RAISE(ABORT, 'refused'); END",
    )
    .await;

    let (status, body) =
        common::post_json(&harness.router, "/api/v1/backups/runs", json!({})).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    let runs = harness.database.backup_runs(10).await.expect("runs");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].state, rd_core::BackupRunState::Failed);
    assert_eq!(runs[0].error_code.as_deref(), Some("backup.run_failed"));

    run(&pool, "DROP TRIGGER refuse_destinations").await;
    pool.close().await;
    let next = next_backup(&harness).await;
    // No passphrase is set up; what counts is that the run was taken.
    assert_eq!(next.error_code.as_deref(), Some("backup.key_missing"));
}

/// The caller goes away while the database writer is about to make the row: the run is not the
/// request's, so it goes on and ends its row.
#[tokio::test]
async fn a_run_whose_caller_went_away_is_ended_all_the_same() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    let pool = beside(&harness).await;
    let mut lock = pool.acquire().await.expect("connection");
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut *lock)
        .await
        .expect("hold the write lock");
    // Each request reaches the writer and waits there; the pause only has to outlast the way.
    for _ in 0..3 {
        let request = common::post_json(&harness.router, "/api/v1/backups/runs", json!({}));
        assert!(
            tokio::time::timeout(Duration::from_millis(400), request)
                .await
                .is_err(),
            "the row cannot be written while the lock is held"
        );
    }
    sqlx::query("COMMIT")
        .execute(&mut *lock)
        .await
        .expect("release");
    drop(lock);
    pool.close().await;

    let first = common::eventually(
        Duration::from_secs(60),
        "the abandoned run to end",
        || async {
            let runs = harness.database.backup_runs(10).await.expect("runs");
            runs.into_iter()
                .last()
                .filter(|run| run.state != rd_core::BackupRunState::Running)
        },
    )
    .await;
    assert_eq!(first.error_code.as_deref(), Some("backup.key_missing"));
    next_backup(&harness).await;
}

/// The end of a run that cannot be written is written once it can be.
#[tokio::test]
async fn the_end_of_a_run_is_recorded_once_the_database_takes_it() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    let pool = beside(&harness).await;
    run(
        &pool,
        "CREATE TRIGGER refuse_ends BEFORE UPDATE ON backup_runs \
         BEGIN SELECT RAISE(ABORT, 'refused'); END",
    )
    .await;
    let id = super::start_by_hand(&harness).await;
    // A refused write leaves nothing to wait for. Were the run slower than this pause, its end
    // would be written at the first attempt and the test would show less, not fail.
    tokio::time::sleep(Duration::from_millis(300)).await;
    run(&pool, "DROP TRIGGER refuse_ends").await;
    pool.close().await;

    let ended = finished(&harness, &id).await;
    assert_eq!(ended.error_code.as_deref(), Some("backup.key_missing"));
    next_backup(&harness).await;
}
