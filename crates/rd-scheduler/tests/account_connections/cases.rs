//! How the files of an account share its connections while they run (RD-1690-02).

use std::{
    path::Path,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use rd_core::{DownloadFile, DownloadState};
use rd_scheduler::{AccountConnectionsReport, SchedulerHandle};

use super::{
    MIB, account,
    common::row,
    hoster_files, install,
    limited_server::{LimitedServer, byte_at},
    named_files, settled, start,
};

async fn database(directory: &Path) -> rd_db::Database {
    rd_db::Database::open(directory.join("shared.sqlite3"))
        .await
        .expect("database")
}

fn report(scheduler: &SchedulerHandle) -> AccountConnectionsReport {
    scheduler
        .account_connections()
        .into_iter()
        .next()
        .expect("the account was used")
}

/// Waits until `reached`, at most 60 s.
async fn until(what: &str, mut reached: impl AsyncFnMut() -> bool) {
    let begun = Instant::now();
    while !reached().await {
        assert!(begun.elapsed() < Duration::from_secs(60), "never: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn used(scheduler: &SchedulerHandle) {
    until("the account is used", async || {
        !scheduler.account_connections().is_empty()
    })
    .await;
}

/// Every file is complete, holds the hoster's bytes and left no connection counted.
async fn completed(
    scheduler: &SchedulerHandle,
    database: &rd_db::Database,
    server: &LimitedServer,
    directory: &Path,
    files: &[DownloadFile],
) {
    for file in settled(database, files).await {
        assert_eq!(
            file.state,
            DownloadState::Completed,
            "{}: {:?}",
            file.file_name,
            file.last_error
        );
        let package = database
            .get_package(file.package_id)
            .await
            .expect("package")
            .expect("package");
        let path = Path::new(&package.destination).join(&file.file_name);
        assert!(path.starts_with(directory));
        let bytes = tokio::fs::read(&path).await.expect("the finished file");
        let code = file.source.path().trim_matches('/').to_owned();
        assert_eq!(bytes.len() as u64, server.size_of(&code));
        let wrong = (0_u64..)
            .zip(&bytes)
            .find(|(position, byte)| byte_at(*position) != **byte);
        assert_eq!(wrong, None, "{}", file.file_name);
    }
    until("every connection given back", async || {
        let report = report(scheduler);
        (report.open, report.unanswered, report.waiting_chunks) == (0, 0, 0)
    })
    .await;
}

/// The tail of a list: the files that finish give their connections to the one that runs on,
/// which has more of them than it began with.
#[tokio::test]
async fn a_running_file_takes_the_connections_the_others_give_back() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = database(directory.path()).await;
    let server = LimitedServer::start(8 * MIB, 6).await;
    let scheduler = start(directory.path(), &database, 10).await;
    let asked = install(&scheduler, &server, None);
    let account = account(&database).await;
    // So long that most of it is left when the last small one ends, which may have to wait for
    // its next attempt.
    let mut files = named_files(&scheduler, directory.path(), account, &["huge"]).await;
    files.extend(hoster_files(&scheduler, directory.path(), account, 5).await);

    used(&scheduler).await;
    until(
        "the big file runs alone on most of the connections",
        async || {
            let report = report(&scheduler);
            report.open_files == 1 && report.open >= 5
        },
    )
    .await;
    completed(&scheduler, &database, &server, directory.path(), &files).await;
    assert_eq!(asked.links.load(Ordering::SeqCst), files.len());
    let report = report(&scheduler);
    assert_eq!(report.most_at_once, 6, "{report:?}");
    scheduler.shutdown().await.expect("shutdown");
}

/// Everything is refused for a moment while nothing of the account runs: the attempt is spent as
/// for any failure, but the link the file has is not thrown away.
#[tokio::test]
async fn a_disturbance_costs_no_further_link() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = database(directory.path()).await;
    let server = LimitedServer::start(8 * MIB, 6).await;
    let scheduler = start(directory.path(), &database, 4).await;
    let asked = install(&scheduler, &server, None);
    let account = account(&database).await;
    server.occupy(100);
    let files = hoster_files(&scheduler, directory.path(), account, 3).await;
    until("a file waits for its next attempt", async || {
        row(&database, files[0].id).await.state == DownloadState::RetryWait
    })
    .await;
    server.release();
    completed(&scheduler, &database, &server, directory.path(), &files).await;
    assert_eq!(asked.links.load(Ordering::SeqCst), files.len());
    scheduler.shutdown().await.expect("shutdown");
}

/// A pause and a restart in the middle: what is loaded stays, the content is right and the
/// connections of the stopped files are free again.
#[tokio::test]
async fn files_go_on_after_a_pause_and_a_restart() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = database(directory.path()).await;
    let server = LimitedServer::start(7 * MIB, 4).await;
    let scheduler = start(directory.path(), &database, 4).await;
    install(&scheduler, &server, None);
    let account = account(&database).await;
    let files = named_files(
        &scheduler,
        directory.path(),
        account,
        &["big0", "big1", "big2"],
    )
    .await;
    used(&scheduler).await;
    // Whichever file came first may hold every connection for a while.
    let loaded = async || {
        let mut loaded = 0;
        for file in &files {
            loaded += row(&database, file.id).await.committed_bytes.get();
        }
        loaded
    };
    until("every connection is used", async || {
        report(&scheduler).open == 4 && loaded().await > 0
    })
    .await;

    for file in &files {
        scheduler.pause(file.id).await.expect("pause");
    }
    until("the paused files hold no connection", async || {
        let report = report(&scheduler);
        report.open + report.unanswered + report.waiting_chunks == 0
    })
    .await;
    let kept = loaded().await;
    assert!(kept > 0);
    for file in &files {
        until("paused", async || {
            let state = row(&database, file.id).await.state;
            assert_ne!(state, DownloadState::Completed, "too small for this test");
            state == DownloadState::Paused
        })
        .await;
        scheduler.resume(file.id).await.expect("resume");
    }
    until("the files run again", async || report(&scheduler).open >= 2).await;

    // Held over the restart until the resolver is there, which a real start loads first.
    scheduler.pause_queue_until_resumed().await.expect("pause");
    scheduler.shutdown().await.expect("shutdown");
    let scheduler = start(directory.path(), &database, 4).await;
    install(&scheduler, &server, None);
    assert!(loaded().await >= kept, "nothing begins again");
    scheduler.resume_queue().await.expect("resume");
    used(&scheduler).await;
    completed(&scheduler, &database, &server, directory.path(), &files).await;
    scheduler.shutdown().await.expect("shutdown");
}

/// Files whose server answers `503` for good, among others of the account: the others load as if
/// they were not there, and the broken ones end up as failed attempts with the link they had.
#[tokio::test]
async fn files_on_a_broken_server_hold_up_nobody() {
    for limit in [6, 1000] {
        let directory = tempfile::tempdir().expect("tempdir");
        let database = database(directory.path()).await;
        let server = LimitedServer::start(4 * MIB, limit).await;
        let scheduler = start(directory.path(), &database, 4).await;
        let asked = install(&scheduler, &server, None);
        let account = account(&database).await;
        let broken = ["broken0", "broken1", "broken2"];
        let broken = named_files(&scheduler, directory.path(), account, &broken).await;
        let files = hoster_files(&scheduler, directory.path(), account, 12).await;
        completed(&scheduler, &database, &server, directory.path(), &files).await;
        assert!(
            asked.links.load(Ordering::SeqCst) <= files.len() + broken.len(),
            "one link a file"
        );
        for file in &files {
            assert_eq!(
                row(&database, file.id).await.retry_count,
                0,
                "no attempt lost"
            );
        }
        // 1.68 asked about every quarter of a second.
        let refused = server.refused.load(Ordering::SeqCst);
        assert!(refused <= 60, "{refused} refused");
        for file in broken {
            assert_ne!(
                row(&database, file.id).await.state,
                DownloadState::Completed
            );
        }
        scheduler.shutdown().await.expect("shutdown");
    }
}
