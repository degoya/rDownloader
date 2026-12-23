//! A category move during post-processing (RD-1290-01): held back while the pipeline owns the
//! folder, carried over by itself once the package is completed or failed.

use std::path::Path;
use std::time::Duration;

use rd_core::{DownloadFile, DownloadState, PackageState};

use super::super::tests::paused_package;
use super::postprocess_ended;
use crate::SchedulerHandle;

/// Completes the paused file the way a finished transfer does.
async fn complete(scheduler: &SchedulerHandle, file: &DownloadFile) {
    for state in [
        DownloadState::Downloading,
        DownloadState::Verifying,
        DownloadState::Completed,
    ] {
        scheduler
            .database
            .transition_download(file.id, state)
            .await
            .expect("transition");
    }
}

async fn set_state(scheduler: &SchedulerHandle, file: &DownloadFile, state: PackageState) {
    let stage =
        (state == PackageState::Postprocessing).then_some(rd_core::PostprocessStage::Extracting);
    scheduler
        .database
        .set_package_state(file.package_id, state, stage, None, None)
        .await
        .expect("package state");
}

/// Points the package at `destination` the way a category change does, and asks for the move
/// as its endpoint does.
async fn move_to(scheduler: &SchedulerHandle, file: &DownloadFile, destination: &Path) {
    point_at(scheduler, file, destination).await;
    scheduler
        .relocate_package(file.package_id)
        .await
        .expect("relocate");
}

/// The first phase of a category change alone: the row names `destination`.
async fn point_at(scheduler: &SchedulerHandle, file: &DownloadFile, destination: &Path) {
    scheduler
        .database
        .update_packages(
            vec![file.package_id],
            rd_db::PackageChange {
                category: Some(rd_db::CategoryAssignment {
                    category_id: None,
                    destinations: std::collections::HashMap::from([(
                        file.package_id,
                        destination.to_string_lossy().into_owned(),
                    )]),
                }),
                ..Default::default()
            },
        )
        .await
        .expect("category change");
}

/// Asserts the move is still outstanding and nothing left the old folder.
async fn assert_held_back(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    old: &Path,
    new: &Path,
) {
    assert!(
        old.join(&file.file_name).exists(),
        "the archive left mid-pipeline"
    );
    assert!(
        !new.exists(),
        "the new folder appeared before the pipeline ended"
    );
    assert!(
        scheduler
            .database
            .package_previous_destination(file.package_id)
            .await
            .expect("previous destination")
            .is_some(),
        "the held-back move was forgotten"
    );
}

/// Waits until the package's data is in `new` and the move is no longer outstanding.
async fn await_moved(scheduler: &SchedulerHandle, file: &DownloadFile, new: &Path) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let outstanding = scheduler
            .database
            .package_previous_destination(file.package_id)
            .await
            .expect("previous destination");
        if outstanding.is_none() && new.join(&file.file_name).exists() {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the move never followed the end of post-processing"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_move_waits_for_post_processing_and_follows_when_it_ends() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, old) = paused_package(temporary.path()).await;
    tokio::fs::create_dir_all(&old).await.expect("old folder");
    tokio::fs::write(old.join(&file.file_name), b"archive")
        .await
        .expect("archive");
    complete(&scheduler, &file).await;
    set_state(&scheduler, &file, PackageState::Postprocessing).await;

    let new = temporary.path().join("updates").join("Example Package");
    move_to(&scheduler, &file, &new).await;
    assert_held_back(&scheduler, &file, &old, &new).await;

    // What the unpack writes before it ends, then the end.
    tokio::fs::write(old.join("unpacked.bin"), b"output")
        .await
        .expect("output");
    set_state(&scheduler, &file, PackageState::Completed).await;

    await_moved(&scheduler, &file, &new).await;
    assert_eq!(
        tokio::fs::read(new.join("unpacked.bin"))
            .await
            .expect("unpacked output"),
        b"output",
        "the unpacked output did not follow"
    );
    assert!(!old.exists(), "the old package folder stayed behind");
}

/// The last file settled and the pipeline has not written its state yet: the folder is already
/// the pipeline's, so the move waits; a failed pipeline ends it as well as a finished one.
#[tokio::test]
async fn a_settled_package_waits_for_its_pipeline_to_start_and_end() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, old) = paused_package(temporary.path()).await;
    tokio::fs::create_dir_all(&old).await.expect("old folder");
    tokio::fs::write(old.join(&file.file_name), b"archive")
        .await
        .expect("archive");
    complete(&scheduler, &file).await;

    let new = temporary.path().join("updates").join("Example Package");
    move_to(&scheduler, &file, &new).await;
    assert_held_back(&scheduler, &file, &old, &new).await;

    set_state(&scheduler, &file, PackageState::Postprocessing).await;
    set_state(&scheduler, &file, PackageState::Failed).await;

    await_moved(&scheduler, &file, &new).await;
    assert!(!old.exists(), "the old package folder stayed behind");
}

#[test]
fn only_a_new_outcome_ends_post_processing() {
    let package = rd_core::PackageId::new();
    let event = |state: &str, previous: &str| {
        rd_core::EventEnvelope::new(
            rd_core::EventKind::PackageState,
            serde_json::json!({ "package_id": package, "state": state, "previous": previous }),
        )
    };
    assert_eq!(
        postprocess_ended(&event("completed", "postprocessing")),
        Some(package)
    );
    assert_eq!(
        postprocess_ended(&event("failed", "downloading")),
        Some(package)
    );
    assert_eq!(postprocess_ended(&event("completed", "completed")), None);
    assert_eq!(
        postprocess_ended(&event("postprocessing", "downloading")),
        None
    );
}

/// The end of an attempt asks for its package's move; a package with none outstanding does
/// not wait for the turn of the moves.
#[tokio::test]
async fn a_package_without_a_move_does_not_wait_for_another_move() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, _destination) = paused_package(temporary.path()).await;
    let _another_move = scheduler.move_turns.packages.turn(file.package_id).await;

    tokio::time::timeout(
        Duration::from_secs(5),
        scheduler.relocate_package(file.package_id),
    )
    .await
    .expect("answered without the lock")
    .expect("nothing to move");
}

/// A file of one package, as the LinkGrabber hands it over.
fn file_spec(name: &str) -> crate::FileSpec {
    crate::FileSpec {
        source: format!("https://example.invalid/{name}")
            .parse()
            .expect("url"),
        file_name: name.to_owned(),
        size: None,
        account_id: None,
        proxy_profile_id: None,
        auth_profile: rd_core::AuthProfileSelection::Auto,
        kind: rd_core::DownloadKind::Http,
        media: None,
        remote_credential_id: None,
        replay: None,
        mirror_group: None,
        skipped: false,
        enrichment: Vec::new(),
        secret_fragment: None,
        source_set: None,
    }
}

/// RD-1540-05: two packages of one name share their folder. The second one's `file.bin` was
/// skipped by the collision rule, because the first one's is there; its `own.bin` finished. Its
/// category move carries `own.bin` over and leaves the first package's `file.bin` where it is.
#[tokio::test]
async fn a_category_move_carries_only_the_packages_own_finished_files() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, first, old) = paused_package(temporary.path()).await;
    complete(&scheduler, &first).await;
    let (_package, files) = scheduler
        .enqueue_package(
            crate::PackageSpec {
                name: "Example Package".to_owned(),
                destination: temporary.path().join("storage"),
                category_id: None,
                priority: Some(rd_core::DownloadPriority::default()),
                password: None,
                start_paused: true,
                postprocess_level: None,
                script: None,
                enrichment: Vec::new(),
            },
            vec![file_spec("file.bin"), file_spec("own.bin")],
        )
        .await
        .expect("enqueue");
    let [skipped, own] = files.as_slice() else {
        panic!("two files");
    };
    assert_eq!(skipped.package_id, own.package_id);
    scheduler
        .database
        .transition_download(skipped.id, DownloadState::Downloading)
        .await
        .expect("downloading");
    scheduler
        .database
        .record_failure(
            skipped.id,
            rd_core::Failure::coded(
                rd_core::FailureKind::Permanent,
                rd_core::CODE_COLLISION_SKIPPED,
                "the file name is taken and the collision policy is skip".to_owned(),
            ),
            None,
        )
        .await
        .expect("skipped");
    complete(&scheduler, own).await;
    set_state(&scheduler, own, PackageState::Failed).await;
    tokio::fs::create_dir_all(&old).await.expect("old folder");
    tokio::fs::write(old.join("file.bin"), b"the first package's")
        .await
        .expect("first payload");
    tokio::fs::write(old.join("own.bin"), b"the second package's")
        .await
        .expect("own payload");

    let new = temporary.path().join("updates").join("Example Package");
    move_to(&scheduler, own, &new).await;

    assert!(
        new.join("own.bin").exists(),
        "the finished file stayed behind"
    );
    assert_eq!(
        tokio::fs::read(old.join("file.bin"))
            .await
            .expect("the first package's file stayed"),
        b"the first package's"
    );
    assert!(
        !new.join("file.bin").exists(),
        "the stranger's file was carried over"
    );
}

/// RD-1580-11: the category changes again while the package's move runs. The running move read
/// its target before the change, so the data arrives in a folder the row no longer names; the
/// move the change recorded has to happen all the same, from there.
///
/// Without chance: the running move is polled by hand, and not once between the moment its
/// payload is seen in the first folder and the moment the change is written. The scheduler's
/// own tasks are stopped first, since the end of a package asks for its move as well.
#[tokio::test]
async fn a_category_change_while_the_move_runs_is_carried_out_too() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, old) = paused_package(temporary.path()).await;
    scheduler.shutdown.cancel();
    tokio::task::yield_now().await;
    complete(&scheduler, &file).await;
    set_state(&scheduler, &file, PackageState::Completed).await;
    tokio::fs::create_dir_all(&old).await.expect("old folder");
    tokio::fs::write(old.join(&file.file_name), b"payload")
        .await
        .expect("payload");
    let first = temporary.path().join("films").join("Example Package");
    let second = temporary.path().join("series").join("Example Package");

    point_at(&scheduler, &file, &first).await;
    let mut running = std::pin::pin!(scheduler.carry_recorded_moves(file.package_id));
    let arrived = first.join(&file.file_name);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !arrived.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "the first move never carried the payload over"
        );
        tokio::select! {
            biased;
            ended = &mut running => panic!("the first move ended without its payload: {ended:?}"),
            () = tokio::task::yield_now() => {}
        }
    }
    point_at(&scheduler, &file, &second).await;
    running.await.expect("the first move");
    // What the change's endpoint does next; the move it asks for may be done already.
    scheduler
        .relocate_package(file.package_id)
        .await
        .expect("the second move");

    assert_eq!(
        tokio::fs::read(second.join(&file.file_name))
            .await
            .expect("the payload in the folder the row names"),
        b"payload"
    );
    assert!(!arrived.exists(), "a copy stayed in the first folder");
    let outstanding = scheduler
        .database
        .package_previous_destination(file.package_id)
        .await
        .expect("previous destination");
    assert_eq!(outstanding, None, "a move is still recorded");
}
