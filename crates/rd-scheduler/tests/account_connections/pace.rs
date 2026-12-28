//! What the queue notes of its transfers' speed (RD-1710-02).

use rd_core::DownloadState;

use super::{MIB, account, install, limited_server::LimitedServer, named_files, settled, start};

/// The report counts the transfer, names nobody, and goes on after a restart.
#[tokio::test]
async fn the_report_names_nobody_and_survives_a_restart() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_db::Database::open(directory.path().join("pace.sqlite3"))
        .await
        .expect("database");
    let server = LimitedServer::start(MIB, 8).await;
    let scheduler = start(directory.path(), &database, 1).await;
    install(&scheduler, &server, None);
    let account = account(&database).await;
    let files = named_files(&scheduler, directory.path(), account, &["bigsecret"]).await;
    for row in settled(&database, &files).await {
        assert_eq!(row.state, DownloadState::Completed, "{:?}", row.last_error);
    }
    assert!(scheduler.slow_reasons().is_empty());
    let report = scheduler.pace_report();
    let counted: u64 = report.minutes.iter().map(|minute| minute.bytes).sum();
    assert!(counted > 5 * MIB && counted <= 10 * MIB, "{counted}");
    assert_eq!(report.minutes[0].hoster, "slotshoster");
    assert!(report.minutes[0].waited_for_hoster >= 50, "{report:?}");
    assert_eq!(report.connections.len(), 1, "{report:?}");
    assert_eq!(report.connections[0].http_version, "HTTP/1.1");
    scheduler.shutdown().await.expect("shutdown");

    let told = serde_json::to_string(&report).expect("json");
    let id = files[0].id.to_string();
    let (account_id, port) = (account.to_string(), server.port.to_string());
    for name in [
        "secret",
        "127.0.0.1",
        &port,
        "slots.test",
        "slots account",
        &account_id,
        &id,
        "storage",
    ] {
        assert!(!told.contains(name), "{name} is told: {told}");
    }

    let again = start(directory.path(), &database, 1).await;
    let after = again.pace_report();
    assert_eq!(
        after.minutes.iter().map(|minute| minute.bytes).sum::<u64>(),
        counted
    );
    let starts = after
        .events
        .iter()
        .filter(|row| row.event == rd_http::PaceEventKind::ServiceStarted);
    assert_eq!(starts.count(), 2);
    again.shutdown().await.expect("shutdown");
}
