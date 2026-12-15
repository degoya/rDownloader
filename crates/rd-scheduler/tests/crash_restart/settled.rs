//! `scheduler.before_package_move_settled` (RD-1580-11): a move ends by settling its record, and
//! a process that stops between the arrival of the data and that write leaves a move the next
//! pass ends without moving anything a second time.

use rd_core::failpoint::FailpointGuard;

use super::{finished, paused_package};

#[tokio::test]
async fn a_crash_before_the_move_is_settled_leaves_it_recorded_and_ends_on_the_next_pass() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, database, file, destination) = paused_package(temporary.path()).await;
    finished::with_payload(&database, &file, &destination).await;
    let renamed = temporary.path().join("storage").join("New Name");
    let recorded = || async {
        database
            .package_previous_destination(file.package_id)
            .await
            .expect("previous destination")
    };
    database
        .rename_package_directory(
            file.package_id,
            "New Name".to_owned(),
            renamed.to_string_lossy().into_owned(),
        )
        .await
        .expect("rename")
        .expect("package");

    let guard = FailpointGuard::once("scheduler.before_package_move_settled");
    assert!(
        scheduler.relocate_package(file.package_id).await.is_err(),
        "the crash point did not stop the move"
    );
    assert!(guard.fired(), "the crash point was never reached");
    drop(guard);

    // The state a restart finds: the data arrived, and the move is still on record.
    let payload = renamed.join(&file.file_name);
    assert_eq!(
        tokio::fs::read(&payload).await.expect("moved payload"),
        b"payload"
    );
    assert_eq!(
        recorded().await.as_deref(),
        Some(destination.to_string_lossy().as_ref()),
        "the move was taken off the record before it was settled"
    );

    // The restart: the same call, with nothing armed.
    scheduler
        .relocate_package(file.package_id)
        .await
        .expect("the resumed move");

    assert_eq!(
        tokio::fs::read(&payload).await.expect("payload after"),
        b"payload"
    );
    assert!(
        !renamed.join("file (1).bin").exists() && !destination.exists(),
        "the next pass filed a second copy or left the old folder"
    );
    assert_eq!(recorded().await, None, "the move is still recorded");
}
