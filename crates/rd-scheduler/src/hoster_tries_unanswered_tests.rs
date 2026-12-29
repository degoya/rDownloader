//! A request Rapidgator never answered is no refused try (RD-1740-06, #77).

use rd_core::{DownloadState, Failure, FailureKind, Timestamp};

use super::tests::{RAPIDGATOR, after, code, file, installation, refused};
use crate::{common::start, retry::per_hoster};

/// A request that got no answer, as the plugin host reports it.
fn unanswered(code: &str) -> Failure {
    Failure::coded(
        FailureKind::Transient {
            retry_after_seconds: None,
        },
        code,
        "no route to the hoster",
    )
}

const UNANSWERED: [&str; 2] = ["plugin.http_timeout", "plugin.http_error"];

/// The report's own order: a timeout, an error, a restart, a timeout. More of them follow here,
/// and the refusals after them are counted from one.
#[tokio::test]
async fn requests_without_an_answer_are_tried_again_also_after_a_restart() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (scheduler, database) = installation(directory.path()).await;
    let file = file(&scheduler, RAPIDGATOR, None).await;
    for code in UNANSWERED {
        let row = after(&scheduler, &database, &file, unanswered(code)).await;
        assert_eq!(row.state, DownloadState::RetryWait, "{code}");
    }
    scheduler.shutdown().await.expect("shutdown");

    let scheduler = start(directory.path(), &database, 0).await;
    for code in UNANSWERED {
        let row = after(&scheduler, &database, &file, unanswered(code)).await;
        assert_eq!(
            row.state,
            DownloadState::RetryWait,
            "{code} after a restart"
        );
        assert!(row.next_retry_at.is_some(), "the next attempt is set");
    }
    for state in [
        DownloadState::RetryWait,
        DownloadState::RetryWait,
        DownloadState::Failed,
    ] {
        let failure = refused("rapidgator.server_error");
        let row = after(&scheduler, &database, &file, failure).await;
        assert_eq!(row.state, state);
    }
}

/// 1.73.0 stopped a file at the third request without an answer. The start puts it back, and
/// leaves alone what the hoster itself refused and what failed for another reason.
#[tokio::test]
async fn the_start_takes_up_what_stopped_without_an_answer_and_nothing_else() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (scheduler, database) = installation(directory.path()).await;
    let mut stopped = Vec::new();
    for (number, failure, state) in [
        (1, unanswered(UNANSWERED[0]), DownloadState::Queued),
        (2, unanswered(UNANSWERED[1]), DownloadState::Queued),
        (3, refused("rapidgator.server_error"), DownloadState::Failed),
        (4, refused("rapidgator.http_error"), DownloadState::Failed),
    ] {
        let address = format!("https://rapidgator.net/file/{number}/part.rar.html");
        let file = file(&scheduler, &address, None).await;
        database
            .record_failure(file.id, per_hoster::tries_spent(failure, 3), None)
            .await
            .expect("stop");
        stopped.push((file.id, state));
    }
    // Out of attempts by the ordinary rule: that is no wrong stop.
    let spent = file(
        &scheduler,
        "https://rapidgator.net/file/5/part.rar.html",
        None,
    )
    .await;
    database
        .record_failure(spent.id, unanswered(UNANSWERED[0]), None)
        .await
        .expect("fail");
    stopped.push((spent.id, DownloadState::Failed));
    scheduler.shutdown().await.expect("shutdown");

    let _scheduler = start(directory.path(), &database, 0).await;

    for (id, state) in stopped {
        let row = database.get_download(id).await.expect("read").expect("row");
        assert_eq!(row.state, state, "{:?}", row.last_error);
        if state == DownloadState::Queued {
            assert_eq!(code(&row), None);
            let counters = database
                .retry_counters(id)
                .await
                .expect("read")
                .expect("row");
            assert_eq!(counters.attempts, 0, "a fresh budget");
        }
    }
}

/// Why a file is not tried again stands in the log, without its name or its link.
#[tokio::test]
async fn the_log_says_why_a_file_stopped() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (scheduler, database) = installation(directory.path()).await;
    let refused_file = file(&scheduler, RAPIDGATOR, None).await;
    let spent_file = file(
        &scheduler,
        "https://rapidgator.net/file/6/part.rar.html",
        None,
    )
    .await;
    let log = directory.path().join("log");
    let written = std::sync::Arc::new(std::fs::File::create(&log).expect("log"));
    // This test's runtime has one thread, so everything it runs logs to this subscriber.
    let _subscriber = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(written)
            .finish(),
    );

    for _ in 0..3 {
        let failure = refused("rapidgator.server_error");
        after(&scheduler, &database, &refused_file, failure).await;
    }
    let begun = Timestamp::now();
    while after(
        &scheduler,
        &database,
        &spent_file,
        unanswered(UNANSWERED[1]),
    )
    .await
    .state
        != DownloadState::Failed
    {
        assert!(Timestamp::now() < begun + rd_core::SignedDuration::from_secs(60));
    }

    let log = std::fs::read_to_string(&log).expect("read the log");
    for (file, reason) in [
        (&refused_file, "rapidgator.server_error"),
        (&spent_file, UNANSWERED[1]),
    ] {
        let about: Vec<&str> = log
            .lines()
            .filter(|line| {
                line.contains(&file.id.to_string()) && line.contains("after its last try")
            })
            .collect();
        assert_eq!(about.len(), 1, "{log}");
        assert!(about[0].contains(reason), "{}", about[0]);
        for private in ["part1.rar", "part.rar", "rapidgator.net", "no route"] {
            assert!(!about[0].contains(private), "{}", about[0]);
        }
    }
}
