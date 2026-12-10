//! A download that runs when the service stops runs again after the next start.
//!
//! The service's own stop — an update, a restart, the tray's quit — cancels every running file
//! without a reason of the user's. Those files used to be written `Paused`, which the next
//! start leaves alone, so every update paused every running download until somebody resumed it
//! by hand (the 1.12.0 release candidate's self-update run, 2026-10-06). A pause the user asked
//! for must still stay a pause. The source is a local listener that accepts and never answers,
//! so a started file stays started for as long as the case runs.

use rd_core::DownloadState;

mod common;
use common::{listener_file, silent_listener, start, state, until_started};

#[tokio::test]
async fn a_running_download_is_queued_again_after_a_shutdown_and_a_pause_stays_a_pause() {
    let directory = tempfile::tempdir().expect("tempdir");
    let port = silent_listener().await;
    let database = rd_db::Database::open(directory.path().join("shutdown.sqlite3"))
        .await
        .expect("database");
    // One slot: the second file waits, and is paused while it waits.
    let scheduler = start(directory.path(), &database, 1).await;
    let running = listener_file(&scheduler, directory.path(), port).await;
    let paused = listener_file(&scheduler, directory.path(), port).await;
    until_started(&database, running.id).await;
    scheduler.pause(paused.id).await.expect("pause");
    let before = state(&database, running.id).await;
    assert!(
        matches!(
            before,
            DownloadState::Resolving | DownloadState::Downloading
        ),
        "the file has to be running when the service stops, not {before:?}"
    );

    scheduler.shutdown().await.expect("shutdown");
    assert_ne!(
        state(&database, running.id).await,
        DownloadState::Paused,
        "the service's own stop paused a running download"
    );
    assert_eq!(state(&database, paused.id).await, DownloadState::Paused);

    // The next start: the interrupted file is queued again, the paused one stays paused.
    let restarted = start(directory.path(), &database, 1).await;
    assert!(matches!(
        state(&database, running.id).await,
        DownloadState::Queued | DownloadState::Resolving | DownloadState::Downloading
    ));
    assert_eq!(state(&database, paused.id).await, DownloadState::Paused);
    restarted.shutdown().await.expect("shutdown");
}
