//! What a transfer that broke early left is given up where it cannot be continued
//! (RD-1650-18): the download starts over, as it did when nothing had been kept.

use rd_scheduler::{ExternalRunner, RunOutcome};
use tokio_util::sync::CancellationToken;

use crate::{
    fixture_server::{Behaviour, RemoteFile},
    harness::{Harness, payload, run_limits},
};

/// Breaks the first attempt after 50 000 bytes, changes the server, and expects `content` from
/// the second attempt.
async fn starts_over(then: Behaviour, file_now: Option<RemoteFile>) {
    let harness = Harness::start().await;
    harness
        .fixture
        .put("/pub/movie.bin", RemoteFile::new(payload()));
    let file = harness.queue("/pub/movie.bin", "movie.bin").await;
    let package = harness.package_of(&file).await;
    harness.fixture.set_behaviour(Behaviour {
        truncate_after: Some(50_000),
        report_abort: true,
        ..Behaviour::default()
    });
    let broken = harness
        .runner()
        .run(&file, &package, CancellationToken::new(), run_limits())
        .await
        .expect("first run");
    assert!(matches!(broken, RunOutcome::Failed(_)), "{broken:?}");

    harness.fixture.set_behaviour(then);
    let content = file_now
        .as_ref()
        .map_or_else(payload, |file| file.content.clone());
    if let Some(file_now) = file_now {
        harness.fixture.put("/pub/movie.bin", file_now);
    }
    let reloaded = harness
        .database
        .get_download(file.id)
        .await
        .expect("reload")
        .expect("row");
    let outcome = harness
        .runner()
        .run(&reloaded, &package, CancellationToken::new(), run_limits())
        .await
        .expect("second run");
    assert!(matches!(outcome, RunOutcome::Fetched { .. }), "{outcome:?}");
    let written = tokio::fs::read(harness.part_path(&file))
        .await
        .expect("part file");
    assert!(written == content, "{} bytes arrived", written.len());
}

#[tokio::test]
async fn a_server_that_refuses_rest_sends_the_file_from_the_start() {
    starts_over(
        Behaviour {
            refuse_rest: true,
            ..Behaviour::default()
        },
        None,
    )
    .await;
}

/// `350` and then the file from its first byte: too long behind the part that was kept.
#[tokio::test]
async fn a_server_that_ignores_rest_is_asked_again_without_it() {
    starts_over(
        Behaviour {
            ignore_rest: true,
            ..Behaviour::default()
        },
        None,
    )
    .await;
}

/// `350`, and the refusal only once the file is asked for.
#[tokio::test]
async fn a_server_that_refuses_the_file_behind_rest_is_asked_again_without_it() {
    starts_over(
        Behaviour {
            refuse_retr_inside: true,
            ..Behaviour::default()
        },
        None,
    )
    .await;
}

#[tokio::test]
async fn a_file_that_changed_since_the_break_starts_over() {
    let mut content = payload();
    content.reverse();
    let changed = RemoteFile::new(content).modified_at("20260202120000");
    starts_over(Behaviour::default(), Some(changed)).await;
}

#[tokio::test]
async fn a_timestamp_the_server_no_longer_reports_starts_over() {
    starts_over(
        Behaviour {
            refuse_mdtm: true,
            ..Behaviour::default()
        },
        None,
    )
    .await;
}
