//! Cleaning up the backup history (RD-1760-01, issue #84): the newest succeeded run and one
//! still going stay, every other row goes, and no archive is touched. What retention and the
//! verification know of the archives is the ledger, not the history, so both go on as before.

use std::path::Path;

use axum::http::StatusCode;
use rd_core::{BackupOrigin, BackupRunState, Timestamp};
use serde_json::json;

use super::PASSPHRASE;
use crate::backup_destinations::{after_the_second_of, ready, run};
use crate::common::{self, Harness};
use crate::full_backup::add_folder;

const CLEAR: &str = "/api/v1/backups/runs/clear";

async fn begin(harness: &Harness, id: &str) {
    let begun = harness
        .database
        .begin_backup_run(rd_db::NewBackupRun {
            id: id.to_owned(),
            origin: BackupOrigin::Scheduled,
            started_at: Timestamp::now(),
            destination_id: None,
            destination: None,
        })
        .await
        .expect("begin");
    assert!(begun, "{id}");
}

async fn fail(harness: &Harness, id: &str) {
    let outcome = rd_db::BackupRunOutcome::Failed {
        code: "backup.destination_failed".to_owned(),
        detail: "disk full".to_owned(),
    };
    harness
        .database
        .finish_backup_run(id.to_owned(), outcome)
        .await
        .expect("finish");
}

async fn clear(harness: &Harness) -> serde_json::Value {
    let (status, body) =
        common::post_json(&harness.router, CLEAR, json!({ "confirmed": true })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["removed"].clone()
}

async fn history(harness: &Harness) -> Vec<String> {
    let runs = harness.database.backup_runs(50).await.expect("history");
    runs.into_iter().map(|run| run.id).collect()
}

fn lies_in(folder: &Path, run: &rd_db::BackupRun) -> bool {
    folder
        .join(run.archive_name.as_deref().expect("archive"))
        .is_file()
}

#[tokio::test]
async fn cleaning_up_keeps_the_newest_backup_usable_and_every_archive_known() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    ready(&harness).await;
    let nas = directory.path().join("nas");
    let destination = add_folder(&harness, &nas).await;
    let first = run(&harness).await;
    after_the_second_of(&first).await;
    let second = run(&harness).await;
    assert_eq!(second.state, BackupRunState::Succeeded);
    begin(&harness, "failed").await;
    fail(&harness, "failed").await;
    begin(&harness, "interrupted").await;
    harness
        .database
        .interrupt_backup_runs()
        .await
        .expect("interrupt");
    begin(&harness, "going").await;

    let (status, body) =
        common::post_json(&harness.router, CLEAR, json!({ "confirmed": false })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "data_reset.not_confirmed");
    assert_eq!(history(&harness).await.len(), 5);

    assert_eq!(clear(&harness).await, 3);
    assert_eq!(history(&harness).await, ["going", second.id.as_str()]);
    assert!(lies_in(&nas, &first) && lies_in(&nas, &second));
    let kept = harness.database.backup_run(&second.id).await.expect("read");
    assert_eq!(kept.expect("row").destinations, second.destinations);
    let audited = harness
        .database
        .query_audit_records(&rd_db::AuditQuery {
            limit: 50,
            ..rd_db::AuditQuery::default()
        })
        .await
        .expect("audit");
    let record = audited
        .iter()
        .find(|record| record.action.as_str() == "backup_history_cleared")
        .expect("the clean-up is in the audit log");
    let record = serde_json::to_value(record).expect("json");
    assert_eq!(record["details"]["removed_records"], "3", "{record}");

    // The kept one restores by its id and verifies at its destination.
    let source = json!({ "source": { "run_id": second.id }, "passphrase": PASSPHRASE });
    let (status, body) =
        common::post_json(&harness.router, "/api/v1/backups/restore/preview", source).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    fail(&harness, "going").await;
    let archives = harness
        .database
        .backup_archives(Some(&destination))
        .await
        .expect("ledger");
    assert_eq!(archives.len(), 2, "the ledger forgot an archive");
    for archive in &archives {
        let uri = format!("/api/v1/backups/archives/{}/verify", archive.id);
        let (status, body) = common::post_json(&harness.router, &uri, json!({})).await;
        assert!(status.is_success(), "{body}");
        let id = archive.id.clone();
        common::eventually(
            std::time::Duration::from_secs(60),
            "the verification",
            || async {
                let row = harness.database.backup_archive(&id).await.expect("read");
                row.filter(|row| row.verified_at.is_some())
            },
        )
        .await;
    }

    // Retention still removes the archive whose row went, and only what its rule names.
    let (status, body) = common::put_json(
        &harness.router,
        &format!("/api/v1/backups/destinations/{destination}"),
        json!({ "kind": "local", "path": nas.display().to_string(), "keep_last": 2 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    after_the_second_of(&second).await;
    let third = run(&harness).await;
    assert_eq!(third.destinations[0].pruned, 1);
    assert!(!lies_in(&nas, &first), "retention lost sight of it");
    assert!(lies_in(&nas, &second) && lies_in(&nas, &third));
}

#[tokio::test]
async fn cleaning_up_without_a_succeeded_backup_leaves_an_empty_history() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    begin(&harness, "failed").await;
    fail(&harness, "failed").await;
    assert_eq!(clear(&harness).await, 1);
    assert!(history(&harness).await.is_empty());
    assert_eq!(clear(&harness).await, 0);
}
