//! "Clear the entire list" (RD-180-21): every package goes, running ones included.
//!
//! The selection rule is unit-tested in `package_clear`; what is checked here is the path a
//! running file takes through the scheduler — cancelled, then removed — what stays on disk, and
//! that the partial data goes only when it was asked for. The scheduler is parked and the
//! running file's lifecycle written by hand, as the other queue suites do: a live supervisor
//! would race the test for the row.

use crate::common;

use axum::http::StatusCode;
use rd_core::{DownloadId, DownloadState};
use serde_json::json;

/// One package with one direct download; answers `(download id, package destination)`.
async fn queued(
    harness: &common::Harness,
    package: &str,
    file: &str,
) -> (DownloadId, std::path::PathBuf) {
    let (status, created) = common::post_json(
        &harness.router,
        "/api/v1/downloads",
        json!({ "url": format!("https://example.invalid/{file}"), "package_name": package }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let (_, packages) = common::get_json(&harness.router, "/api/v1/packages").await;
    let destination = packages
        .as_array()
        .expect("packages")
        .iter()
        .find(|row| row["id"] == created["package_id"])
        .and_then(|row| row["destination"].as_str())
        .expect("the package has a folder")
        .into();
    (
        created["id"]
            .as_str()
            .expect("id")
            .parse()
            .expect("download id"),
        destination,
    )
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

/// A running file with a staging file and a tool fragment beside its target, and a finished
/// one with its payload. Answers the running id and the three paths.
async fn running_and_finished(
    harness: &common::Harness,
) -> (
    DownloadId,
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let (running, running_folder) = queued(harness, "Running", "movie.mkv").await;
    walk(
        harness,
        running,
        &[DownloadState::Resolving, DownloadState::Downloading],
    )
    .await;
    let staging = running_folder.join(".rdownloader");
    std::fs::create_dir_all(&staging).expect("staging");
    let part = staging.join(format!("{running}.part"));
    std::fs::write(&part, b"partial").expect("part file");
    let fragment = running_folder.join("movie.f137.mkv.part");
    std::fs::write(&fragment, b"partial").expect("fragment");

    let (finished, finished_folder) = queued(harness, "Finished", "done.bin").await;
    walk(
        harness,
        finished,
        &[
            DownloadState::Resolving,
            DownloadState::Downloading,
            DownloadState::Verifying,
        ],
    )
    .await;
    // Its post-processing settled, as `auto_remove` finds it: with the scheduler parked nothing
    // runs the pipeline, and a package waiting for it is the one the clear rightly spares. The
    // package is settled *before* its file completes (RD-1120-09): the completion listener
    // reads the package after the event, sees it settled and asks the pipeline for nothing.
    // Settled afterwards, the listener raced the test: it either queued the package or did
    // not, and a wait for the pipeline to let go could end before it had been asked at all.
    let package_id = harness
        .database
        .get_download(finished)
        .await
        .expect("read")
        .expect("the finished file")
        .package_id;
    harness
        .database
        .set_package_state(
            package_id,
            rd_core::PackageState::Completed,
            None,
            None,
            None,
        )
        .await
        .expect("package completed");
    walk(harness, finished, &[DownloadState::Completed]).await;
    let package = harness
        .database
        .get_package(package_id)
        .await
        .expect("read")
        .expect("the finished package");
    assert_eq!(
        package.state,
        rd_core::PackageState::Completed,
        "the completed file leaves the settled package alone"
    );
    std::fs::create_dir_all(&finished_folder).expect("finished folder");
    let payload = finished_folder.join("done.bin");
    std::fs::write(&payload, b"payload").expect("payload");
    (running, part, fragment, payload)
}

async fn clear(
    harness: &common::Harness,
    body: serde_json::Value,
) -> (StatusCode, serde_json::Value) {
    common::post_json(&harness.router, "/api/v1/packages/clear", body).await
}

#[tokio::test]
async fn the_entire_list_is_not_cleared_without_a_confirmation() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    let (running, ..) = running_and_finished(&harness).await;

    let (status, body) = clear(&harness, json!({ "scope": "everything" })).await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "package.clear_unconfirmed");
    let row = harness
        .database
        .get_download(running)
        .await
        .expect("read")
        .expect("still queued");
    assert_eq!(row.state, DownloadState::Downloading, "nothing was stopped");
}

#[tokio::test]
async fn clearing_the_entire_list_cancels_the_running_file_and_keeps_finished_data() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    let (running, part, fragment, payload) = running_and_finished(&harness).await;

    let (status, body) = clear(
        &harness,
        json!({ "scope": "everything", "confirmed": true }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["removed"], 2, "{body}");
    assert_eq!(body["skipped"], json!([]));
    let (_, packages) = common::get_json(&harness.router, "/api/v1/packages").await;
    assert_eq!(packages, json!([]), "the list is empty");
    assert!(
        harness
            .database
            .get_download(running)
            .await
            .expect("read")
            .is_none(),
        "the running file went through cancel and removal"
    );
    assert!(payload.exists(), "a finished file stays in its folder");
    assert!(!part.exists(), "the staging file goes with every removal");
    assert!(
        fragment.exists(),
        "partial data beside the target stays unless asked"
    );

    let records = harness
        .database
        .query_audit_records(&rd_db::AuditQuery {
            limit: 50,
            ..rd_db::AuditQuery::default()
        })
        .await
        .expect("audit");
    let deleted = records
        .into_iter()
        .map(|record| serde_json::to_value(record).expect("json"))
        .filter(|record| record["action"] == "package_deleted")
        .count();
    assert_eq!(deleted, 2, "one audit record per package");
}

#[tokio::test]
async fn partial_data_goes_only_when_it_was_asked_for() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    let (_, part, fragment, payload) = running_and_finished(&harness).await;

    let (status, body) = clear(
        &harness,
        json!({ "scope": "everything", "confirmed": true, "delete_partial": true }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["removed"], 2, "{body}");
    assert!(
        !fragment.exists(),
        "the unfinished file's fragment is deleted"
    );
    assert!(!part.exists());
    assert!(payload.exists(), "a finished file is never partial data");
}

/// The other scopes are unchanged: a running package is still refused by `all`.
#[tokio::test]
async fn removing_all_stopped_packages_still_spares_the_running_one() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    let (running, part, ..) = running_and_finished(&harness).await;

    let (status, body) = clear(&harness, json!({ "scope": "all" })).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["removed"], 1, "{body}");
    assert_eq!(body["skipped"][0]["code"], "package.members_active");
    assert!(
        harness
            .database
            .get_download(running)
            .await
            .expect("read")
            .is_some()
    );
    assert!(part.exists(), "its data is untouched");
}

/// A package whose files all finished and whose post-processing failed, as a corrupt Usenet set
/// ends; answers the finished volume's path.
async fn finished_in_failed_package(harness: &common::Harness) -> std::path::PathBuf {
    let (volume, folder) = queued(harness, "Corrupt", "set.part01.rar").await;
    walk(
        harness,
        volume,
        &[
            DownloadState::Resolving,
            DownloadState::Downloading,
            DownloadState::Verifying,
        ],
    )
    .await;
    let package_id = harness
        .database
        .get_download(volume)
        .await
        .expect("read")
        .expect("the volume")
        .package_id;
    // Settled before the file completes, for the reason `running_and_finished` gives.
    harness
        .database
        .set_package_state(package_id, rd_core::PackageState::Failed, None, None, None)
        .await
        .expect("package failed");
    walk(harness, volume, &[DownloadState::Completed]).await;
    std::fs::create_dir_all(&folder).expect("folder");
    let payload = folder.join("set.part01.rar");
    std::fs::write(&payload, b"volume").expect("payload");
    payload
}

/// The report: "Remove failed packages + files" took a corrupt Usenet set out of the list and
/// left its RAR volumes on disk. By default every file of the package goes now.
#[tokio::test]
async fn removing_the_failed_packages_deletes_their_finished_files_too() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    let payload = finished_in_failed_package(&harness).await;

    let (status, body) = clear(&harness, json!({ "scope": "failed" })).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["removed"], 1, "{body}");
    assert!(
        !payload.exists(),
        "the finished volume is deleted with its package"
    );
}

/// With `clear_failed_delete_files` off a finished file stays where it is.
#[tokio::test]
async fn the_setting_keeps_the_finished_files_of_failed_packages() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::parked_harness(directory.path()).await;
    let payload = finished_in_failed_package(&harness).await;
    let (_, mut settings) = common::get_json(&harness.router, "/api/v1/settings").await;
    settings["clear_failed_delete_files"] = json!(false);
    // Writing the document re-applies its login switch; the harness set only the flag.
    settings["admin_login_disabled"] = json!(true);
    let (status, body) = common::put_json(&harness.router, "/api/v1/settings", settings).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = clear(&harness, json!({ "scope": "failed" })).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["removed"], 1, "{body}");
    assert!(payload.exists(), "only what did not finish is deleted");
}

/// RD-1650-11: a waiting mirror taken off the list beside the finished file starts nothing, so
/// the scripts and uploads of the package do not run again. The scheduler is live here, since
/// its dispatcher is part of the way to a second run.
#[tokio::test]
async fn a_waiting_mirror_removed_beside_the_finished_file_repeats_no_post_processing() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let mut events = harness.database.subscribe();
    let mut packages = Vec::new();
    for (name, members) in [("mirrored", 3), ("witness", 1)] {
        let files = (0..members)
            .map(|index| rd_scheduler::FileSpec {
                mirror_group: Some(name.to_owned()),
                skipped: index > 0,
                ..crate::package_delete::file_spec(&format!("{name}.bin"))
            })
            .collect();
        let spec = rd_scheduler::PackageSpec {
            name: name.to_owned(),
            destination: directory.path().join("storage"),
            category_id: None,
            priority: Some(rd_core::DownloadPriority::default()),
            password: None,
            start_paused: true,
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        };
        let (package, files) = harness
            .scheduler
            .enqueue_package(spec, files)
            .await
            .expect("enqueue");
        std::fs::create_dir_all(&package.destination).expect("folder");
        let payload = std::path::Path::new(&package.destination).join(format!("{name}.bin"));
        std::fs::write(payload, b"payload").expect("payload");
        packages.push((package.id, files));
    }
    let [(mirrored, mirrors), (witness, single)] = packages.as_slice() else {
        panic!("two packages");
    };
    let finish = [
        DownloadState::Downloading,
        DownloadState::Verifying,
        DownloadState::Completed,
    ];
    let post_processed = |id: rd_core::PackageId| {
        let harness = &harness;
        common::eventually(
            common::WAIT,
            "the package was post-processed",
            move || async move {
                let package = harness.database.get_package(id).await.expect("read");
                package
                    .is_some_and(|package| package.state == rd_core::PackageState::Completed)
                    .then_some(())
            },
        )
    };
    walk(&harness, mirrors[0].id, &finish).await;
    post_processed(*mirrored).await;

    let (status, body) = common::delete_json(
        &harness.router,
        &format!("/api/v1/downloads/{}", mirrors[1].id),
    )
    .await;
    assert!(status.is_success(), "{status}: {body}");

    // A mirror that was woken is stood down again by the dispatcher, and that asks for the
    // pipeline. The witness finishes after it, and packages are taken in order.
    common::eventually(common::WAIT, "the other mirror waits", || async {
        let file = harness
            .database
            .get_download(mirrors[2].id)
            .await
            .expect("read")
            .expect("the other mirror");
        (file.state == DownloadState::Skipped).then_some(())
    })
    .await;
    // The finished file takes the mirror that still waits with it.
    let (status, body) = common::delete_json(
        &harness.router,
        &format!("/api/v1/downloads/{}", mirrors[0].id),
    )
    .await;
    assert!(status.is_success(), "{status}: {body}");
    let left = harness.database.list_downloads().await.expect("list");
    assert_eq!(
        left.iter().map(|file| file.id).collect::<Vec<_>>(),
        [single[0].id]
    );
    walk(&harness, single[0].id, &finish).await;
    post_processed(*witness).await;

    let mut runs = Vec::new();
    while let Ok(event) = events.try_recv() {
        if event.kind == rd_core::EventKind::PackageState && event.payload["state"] == "completed" {
            runs.push(event.payload["package_id"].clone());
        }
    }
    assert_eq!(runs, [json!(mirrored), json!(witness)]);
}
