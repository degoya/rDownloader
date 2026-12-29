//! The removal without a delay (RD-1730-05): a finished package leaves the list on the event that
//! ends its last piece of work, and stays while one is running or due.
//!
//! Every reason to stay has its own case in `rd-db` (`tests/finished_package.rs`), where the
//! answer is given; here the loop, the pipeline and the automations are the real ones. The loop's
//! regular round is a minute, [`IN_TIME`] half of one: what goes in time went on an event. That a
//! package *stays* is concluded once a second one, finished after it, has gone: one pass asks
//! about both.

use crate::common;

use std::{path::PathBuf, time::Duration};

use axum::http::StatusCode;
use rd_core::{DownloadId, DownloadState, PackageId, PackageState};
use serde_json::json;

const DONE: [DownloadState; 4] = [
    DownloadState::Resolving,
    DownloadState::Downloading,
    DownloadState::Verifying,
    DownloadState::Completed,
];

/// Well before the loop's next regular round, and long enough for the automations' own, which
/// comes every five seconds.
const IN_TIME: Duration = Duration::from_secs(30);

struct Package {
    id: PackageId,
    file: DownloadId,
    payload: PathBuf,
}

/// Switches the removal on, without a delay.
async fn remove_at_once(harness: &common::Harness, keep_failed: bool) {
    let (status, saved) = common::patch_json(
        &harness.router,
        "/api/v1/settings",
        json!({
            "auto_remove_finished": true,
            "auto_remove_delay_hours": 0,
            "auto_remove_keep_failed": keep_failed,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    // Saving the settings re-reads the login switch, which this harness keeps off by hand.
    harness.state.access.auth.set_disabled(true);
}

/// A package of one queued file whose payload is already on disk.
async fn package(harness: &common::Harness, name: &str) -> Package {
    let file_name = format!("{name}.mkv");
    let (status, created) = common::post_json(
        &harness.router,
        "/api/v1/downloads",
        json!({ "url": format!("https://example.invalid/{file_name}"), "package_name": name }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id: PackageId = created["package_id"]
        .as_str()
        .expect("package")
        .parse()
        .expect("package id");
    let row = harness
        .database
        .get_package(id)
        .await
        .expect("read")
        .expect("package row");
    std::fs::create_dir_all(&row.destination).expect("folder");
    let payload = PathBuf::from(&row.destination).join(&file_name);
    std::fs::write(&payload, b"payload").expect("payload");
    Package {
        id,
        file: created["id"]
            .as_str()
            .expect("file")
            .parse()
            .expect("download id"),
        payload,
    }
}

async fn walk(harness: &common::Harness, id: DownloadId, states: &[DownloadState]) {
    for state in states {
        harness
            .database
            .transition_download(id, *state)
            .await
            .expect("transition");
    }
}

async fn state(harness: &common::Harness, id: PackageId) -> Option<PackageState> {
    harness
        .database
        .get_package(id)
        .await
        .expect("read")
        .map(|package| package.state)
}

async fn gone(harness: &common::Harness, package: &Package, what: &str) {
    common::eventually(IN_TIME, what, || async {
        state(harness, package.id).await.is_none().then_some(())
    })
    .await;
    assert!(package.payload.is_file(), "{what}: the file stays on disk");
}

/// Waits until the pipeline has let go of the package and it counts as finished.
async fn settled(harness: &common::Harness, id: PackageId) {
    common::eventually(common::WAIT, "the package was never completed", || async {
        let idle = !harness.state.queue.extraction.pending().await.contains(&id);
        (idle && state(harness, id).await == Some(PackageState::Completed)).then_some(())
    })
    .await;
}

/// Finishes a second package and waits until it left: the pass that took it asked about every
/// package that was finished before.
///
/// The package is completed by hand before its file is, so the pipeline is asked for nothing: it
/// works on one package at a time, and in one case here it is busy.
async fn witness(harness: &common::Harness, name: &str) {
    let other = package(harness, name).await;
    walk(harness, other.file, &DONE[..3]).await;
    harness
        .database
        .set_package_state(other.id, PackageState::Completed, None, None, None)
        .await
        .expect("completed");
    walk(harness, other.file, &DONE[3..]).await;
    gone(harness, &other, "the witness never left").await;
}

#[tokio::test]
async fn a_finished_package_leaves_without_the_long_tick_and_its_file_stays() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    remove_at_once(&harness, true).await;
    let finished = package(&harness, "Finished").await;
    let waiting = package(&harness, "Waiting").await;

    walk(&harness, finished.file, &DONE).await;

    gone(&harness, &finished, "the finished package never left").await;
    assert!(
        harness
            .database
            .get_download(finished.file)
            .await
            .expect("lookup")
            .is_none(),
        "its row went with it"
    );
    assert!(state(&harness, waiting.id).await.is_some());
}

#[tokio::test]
async fn a_seeding_package_stays_until_the_seeding_ended() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    remove_at_once(&harness, true).await;
    let seeding = package(&harness, "Seeding").await;
    walk(
        &harness,
        seeding.file,
        &[
            DownloadState::Resolving,
            DownloadState::Downloading,
            DownloadState::Seeding,
        ],
    )
    .await;
    harness
        .database
        .set_package_state(seeding.id, PackageState::Completed, None, None, None)
        .await
        .expect("completed while it seeds");
    settled(&harness, seeding.id).await;

    witness(&harness, "Witness").await;
    assert!(state(&harness, seeding.id).await.is_some(), "it seeds on");

    walk(&harness, seeding.file, &[DownloadState::Completed]).await;
    gone(&harness, &seeding, "the package never left after seeding").await;
}

/// A failed file keeps its package or not, as the setting beside the delay says.
#[tokio::test]
async fn a_package_with_a_failed_file_follows_the_setting() {
    for keep_failed in [true, false] {
        let directory = tempfile::tempdir().expect("tempdir");
        let harness = common::parked_harness(directory.path()).await;
        remove_at_once(&harness, keep_failed).await;
        let failed = package(&harness, "Failed").await;
        walk(&harness, failed.file, &[DownloadState::Resolving]).await;
        harness
            .database
            .record_failure(
                failed.file,
                rd_core::Failure::new(rd_core::FailureKind::Permanent, "gone"),
                None,
            )
            .await
            .expect("failure");
        // By hand: whether the pipeline completes a package of failures is not the question.
        harness
            .database
            .set_package_state(failed.id, PackageState::Completed, None, None, None)
            .await
            .expect("completed");

        if keep_failed {
            witness(&harness, "Witness").await;
            assert!(state(&harness, failed.id).await.is_some(), "it is kept");
        } else {
            gone(&harness, &failed, "the failed package never left").await;
        }
    }
}

/// The automation is asked for by the very event that makes the package removable.
#[tokio::test]
async fn an_automation_on_the_finished_package_has_run_before_it_leaves() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    remove_at_once(&harness, true).await;
    let (status, created) = common::post_json(
        &harness.router,
        "/api/v1/automations",
        json!({
            "name": "After a package",
            "enabled": true,
            "trigger": "package_completed",
            "condition": { "type": "always" },
            "actions": [{ "kind": "set_priority", "priority": "high" }]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let finished = package(&harness, "Finished").await;

    walk(&harness, finished.file, &DONE).await;
    gone(&harness, &finished, "the finished package never left").await;

    let runs = harness
        .database
        .automation_runs(None, 10)
        .await
        .expect("runs");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].state, rd_automation::RunState::Completed);
}

/// The real pipeline: the script waits for a file of the test's, and the package with it.
#[cfg(unix)]
#[tokio::test]
async fn a_running_script_keeps_the_package_until_it_ended() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    remove_at_once(&harness, true).await;
    let scripts = directory.path().join("scripts");
    std::fs::create_dir_all(&scripts).expect("scripts");
    std::fs::write(
        scripts.join("wait.sh"),
        "#!/bin/sh\n: > \"$RD_FINAL_DIR/started\"\n\
         while [ ! -e \"$RD_FINAL_DIR/go\" ]; do sleep 0.05; done\n",
    )
    .expect("script");
    let scripted = package(&harness, "Scripted").await;
    harness
        .database
        .update_packages(
            vec![scripted.id],
            rd_db::PackageChange {
                script: Some(Some("wait.sh".to_owned())),
                ..Default::default()
            },
        )
        .await
        .expect("script");
    let folder = scripted.payload.parent().expect("folder").to_owned();

    walk(&harness, scripted.file, &DONE).await;
    common::eventually(common::WAIT, "the script never started", || async {
        folder.join("started").is_file().then_some(())
    })
    .await;

    witness(&harness, "Witness").await;
    assert!(state(&harness, scripted.id).await.is_some(), "it waits");

    std::fs::write(folder.join("go"), b"").expect("go");
    gone(
        &harness,
        &scripted,
        "the package never left after its script",
    )
    .await;
}
