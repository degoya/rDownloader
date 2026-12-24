//! Pausing and resuming many files at once (RD-1250-08): the running ones stopped by their
//! tokens, the held ones refused, the rest through the one transaction.

use rd_core::{DownloadId, DownloadState, Failure, SignedDuration, Timestamp};
use tokio_util::sync::CancellationToken;

use super::super::tests::paused_package;

/// A running file is stopped by its token and keeps its stop reason for its worker; a waiting
/// one is paused in the batch and lets its reason go; an unknown id is refused on its own.
#[tokio::test]
async fn a_pause_of_many_stops_the_running_files_and_pauses_the_waiting_ones() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, _destination) = paused_package(temporary.path()).await;
    // Queued under a reason of its own, so the supervisor does not start it meanwhile.
    scheduler
        .active
        .lock()
        .await
        .reasons
        .insert(file.id, crate::StopReason::Paused);
    scheduler
        .database
        .transition_download(file.id, DownloadState::Queued)
        .await
        .expect("queued");
    let running = DownloadId::new();
    let token = CancellationToken::new();
    scheduler
        .active
        .lock()
        .await
        .tokens
        .insert(running, token.clone());
    let unknown = DownloadId::new();

    let answers = scheduler.pause_many(&[running, file.id, unknown]).await;
    assert!(answers[0].is_ok() && answers[1].is_ok(), "{answers:?}");
    assert_eq!(
        answers[2].as_ref().err().and_then(rd_db::store_kind),
        Some(rd_db::StoreErrorKind::NotFound)
    );
    assert!(token.is_cancelled(), "the running file was stopped");
    let state = scheduler
        .database
        .get_download(file.id)
        .await
        .expect("read")
        .expect("row")
        .state;
    assert_eq!(state, DownloadState::Paused);
    let mut active = scheduler.active.lock().await;
    assert!(
        active.reasons.contains_key(&running),
        "its worker writes the pause"
    );
    assert!(!active.reasons.contains_key(&file.id));
    assert!(!active.reasons.contains_key(&unknown));
    active.tokens.remove(&running);
    active.reasons.remove(&running);
}

/// A file a reset or removal holds is refused, as the single resume refuses it, and stays
/// paused; the stop reason of the others goes.
#[tokio::test]
async fn a_resume_of_many_refuses_a_held_file() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, _destination) = paused_package(temporary.path()).await;
    scheduler.active.lock().await.held.insert(file.id, 1);
    let unknown = DownloadId::new();

    let answers = scheduler.resume_many(&[file.id, unknown]).await;
    let kinds: Vec<_> = answers
        .iter()
        .map(|answer| answer.as_ref().err().and_then(rd_db::store_kind))
        .collect();
    assert_eq!(
        kinds,
        [
            Some(rd_db::StoreErrorKind::WrongState),
            Some(rd_db::StoreErrorKind::NotFound)
        ]
    );
    let state = scheduler
        .database
        .get_download(file.id)
        .await
        .expect("read")
        .expect("row")
        .state;
    assert_eq!(state, DownloadState::Paused, "a held file is not queued");
    scheduler.active.lock().await.release_hold(&file.id);
}

/// Only what waits for the cause named is queued again, and without its due time coming first
/// (RD-1650-17).
#[tokio::test]
async fn files_waiting_for_a_cause_put_right_go_on_at_once() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let database = rd_db::Database::open(temporary.path().join("waiting.sqlite3"))
        .await
        .expect("database");
    let scheduler = crate::common::start(temporary.path(), &database, 0).await;
    let mut files = Vec::new();
    for code in ["usenet.login_refused", "usenet.server_unavailable"] {
        let file = crate::common::listener_file(&scheduler, temporary.path(), 9).await;
        let failure = Failure::coded(crate::common::transient(), code, "refused");
        let due = Timestamp::now() + SignedDuration::from_hours(1);
        database
            .record_failure(file.id, failure, Some(due))
            .await
            .expect("waits");
        files.push(file.id);
    }

    let queued = scheduler
        .retry_waiting_for("usenet.login_refused")
        .await
        .expect("queued");

    assert_eq!(queued, 1);
    let states = [
        crate::common::state(&database, files[0]).await,
        crate::common::state(&database, files[1]).await,
    ];
    assert_eq!(states, [DownloadState::Queued, DownloadState::RetryWait]);
    scheduler.shutdown().await.expect("shutdown");
}
