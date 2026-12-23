//! A server that stops answering, or never stops (RD-1620-13): every step ends within its time,
//! a listing ends at its bounds, a stop does not wait, and a server that is only slow is served.

use std::{
    future::Future,
    time::{Duration, Instant},
};

use rd_core::{Failure, FailureKind, ListingLimit, MAX_REMOTE_ENTRIES, RemoteTarget};
use rd_http::RangeSource;
use rd_scheduler::{ExternalRunner, RunOutcome};
use tokio_util::sync::CancellationToken;

use crate::{
    CONNECT_FAILED, FtpRunner, FtpService, LISTING_TOO_LARGE, Probed,
    fixture_server::{Behaviour, RemoteFile},
    harness::{Harness, payload, run_limits},
};

/// The time a silent server gets here in place of the configured one.
const SHORT: Duration = Duration::from_secs(1);

/// [`SHORT`] and longer ones, for a test that has to get past the steps before the silent one: a
/// busy machine can use a second up on any of them.
fn steps() -> impl Iterator<Item = Duration> {
    [1, 2, 4, 8, 16].into_iter().map(|times| SHORT * times)
}

/// Panics when `work` does not end by itself; far above every bound but the configured minute.
async fn ends<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(40), work)
        .await
        .expect("it waited on the server without an end")
}

fn silent_on(command: &'static str) -> Behaviour {
    Behaviour {
        silent_on: Some(command),
        ..Behaviour::default()
    }
}

async fn probe(harness: &Harness, service: &FtpService, path: &str) -> Probed {
    let target = target(harness, path);
    let stored = harness.database.match_remote_credential(&target).await;
    if stored.expect("logins").is_none() {
        harness.credential().await;
    }
    ends(service.probe(&target, None, None))
        .await
        .expect("a result, not an error")
        .0
}

fn target(harness: &Harness, path: &str) -> RemoteTarget {
    let link = format!("ftp://127.0.0.1:{}{path}", harness.fixture.port);
    RemoteTarget::parse(&link.parse().expect("url")).expect("target")
}

/// The failure of a server that did not answer: worth another attempt.
fn assert_unanswered(failure: &Failure) {
    assert_eq!(failure.code.as_deref(), Some(CONNECT_FAILED), "{failure:?}");
    assert!(
        matches!(failure.category, FailureKind::Transient { .. }),
        "{failure:?}"
    );
}

async fn run(
    harness: &Harness,
    service: FtpService,
    cancellation: CancellationToken,
) -> RunOutcome {
    harness
        .fixture
        .put("/pub/movie.bin", RemoteFile::new(payload()));
    let file = harness.queue("/pub/movie.bin", "movie.bin").await;
    let package = harness.package_of(&file).await;
    let runner = FtpRunner::new(service);
    ends(runner.run(&file, &package, cancellation, run_limits()))
        .await
        .expect("a result, not an error")
}

#[tokio::test]
async fn a_probe_ends_at_whichever_command_gets_no_answer() {
    let harness = Harness::start().await;
    harness.fixture.put_directory("/pub");
    let service = harness.service.clone().with_step(SHORT);
    for command in ["USER", "FEAT", "SIZE", "CWD", "PASV", "LIST"] {
        harness.fixture.set_behaviour(Behaviour {
            // Without `MLSD` the listing is asked for with `LIST`.
            refuse_mlsd: command == "LIST",
            ..silent_on(command)
        });
        match probe(&harness, &service, "/pub").await {
            Probed::Failed(failure) => assert_unanswered(&failure),
            Probed::Resolved(listing) => panic!("silent on {command}, yet {listing:?}"),
        }
    }
}

#[tokio::test]
async fn nothing_more_is_asked_of_a_server_that_stopped_answering() {
    for step in steps() {
        let harness = Harness::start().await;
        harness.fixture.put_directory("/pub");
        harness.fixture.set_behaviour(silent_on("MLSD"));
        let service = harness.service.clone().with_step(step);

        let probed = probe(&harness, &service, "/pub").await;

        assert!(matches!(probed, Probed::Failed(_)));
        let commands = harness.fixture.commands.lock().expect("commands").clone();
        if commands.iter().any(|command| command == "MLSD") {
            assert_eq!(commands.last().map(String::as_str), Some("MLSD"));
            return;
        }
    }
    panic!("no probe came as far as the listing");
}

#[tokio::test]
async fn a_listing_without_an_end_is_cut_where_a_review_ends() {
    let harness = Harness::start().await;
    harness.fixture.put_directory("/pub");
    harness.fixture.set_behaviour(Behaviour {
        endless_listing: Some(b"type=file;size=1; a.bin\r\n"),
        ..Behaviour::default()
    });
    match probe(&harness, &harness.service, "/pub").await {
        Probed::Resolved(listing) => {
            assert_eq!(listing.entries.len(), MAX_REMOTE_ENTRIES);
            assert_eq!(listing.truncated, Some(ListingLimit::EntryCount));
        }
        Probed::Failed(failure) => panic!("{failure:?}"),
    }
}

/// Lines that name nothing usable, one line that never ends, and nothing but line ends.
#[tokio::test]
async fn a_listing_that_names_nothing_ends_at_its_bounds() {
    let harness = Harness::start().await;
    harness.fixture.put_directory("/pub");
    for piece in [
        b"type=dir; ..\r\n".as_slice(),
        b"no listing at all ".as_slice(),
        b"\r\n".as_slice(),
    ] {
        harness.fixture.set_behaviour(Behaviour {
            endless_listing: Some(piece),
            ..Behaviour::default()
        });
        match probe(&harness, &harness.service, "/pub").await {
            Probed::Failed(failure) => {
                assert_eq!(failure.code.as_deref(), Some(LISTING_TOO_LARGE));
            }
            Probed::Resolved(listing) => panic!("{} entries", listing.entries.len()),
        }
    }
}

#[tokio::test]
async fn a_slow_server_that_answers_in_time_is_listed_and_served() {
    let harness = Harness::start().await;
    harness.fixture.set_behaviour(Behaviour {
        reply_delay: Some(Duration::from_millis(300)),
        ..Behaviour::default()
    });
    // Every reply is well within the step, all of them together are not.
    let service = harness.service.clone().with_step(Duration::from_secs(4));
    let started = Instant::now();
    let outcome = run(&harness, service.clone(), CancellationToken::new()).await;
    assert!(matches!(outcome, RunOutcome::Fetched { .. }), "{outcome:?}");
    harness.fixture.put_directory("/pub");
    match probe(&harness, &service, "/pub").await {
        Probed::Resolved(listing) => assert_eq!(listing.entries.len(), 1),
        Probed::Failed(failure) => panic!("{failure:?}"),
    }
    assert!(started.elapsed() > Duration::from_secs(4));
}

#[tokio::test]
async fn a_transfer_fails_for_another_attempt_at_whichever_command_gets_no_answer() {
    for command in ["PASS", "SIZE", "MDTM", "PASV", "RETR"] {
        let harness = Harness::start().await;
        harness.fixture.set_behaviour(silent_on(command));
        let service = harness.service.clone().with_step(SHORT);
        match run(&harness, service, CancellationToken::new()).await {
            RunOutcome::Failed(failure) => assert_unanswered(&failure),
            other => panic!("silent on {command}, yet {other:?}"),
        }
    }
}

/// The control connection of a long transfer is idle and may be gone at its end. The length of
/// the file says whether it is whole.
#[tokio::test]
async fn a_whole_file_counts_without_the_closing_reply() {
    let mut last = None;
    for step in steps() {
        let harness = Harness::start().await;
        harness.fixture.set_behaviour(Behaviour {
            silent_after_data: true,
            ..Behaviour::default()
        });
        let service = harness.service.clone().with_step(step);
        let outcome = run(&harness, service, CancellationToken::new()).await;
        if let RunOutcome::Fetched { part_path } = &outcome {
            let written = tokio::fs::read(part_path).await.expect("part file");
            assert!(written == payload());
            return;
        }
        last = Some(outcome);
    }
    panic!("{last:?}");
}

#[tokio::test]
async fn a_short_file_without_the_closing_reply_does_not_count() {
    let harness = Harness::start().await;
    harness.fixture.set_behaviour(Behaviour {
        silent_after_data: true,
        truncate_after: Some(50_000),
        ..Behaviour::default()
    });
    let service = harness.service.clone().with_step(SHORT);
    let outcome = run(&harness, service, CancellationToken::new()).await;
    assert!(matches!(outcome, RunOutcome::Failed(_)), "{outcome:?}");
}

/// With the configured minute for each step: only the stop can end the wait this early.
#[tokio::test]
async fn a_stop_does_not_wait_for_a_silent_server() {
    for command in ["USER", "SIZE", "RETR"] {
        let harness = Harness::start().await;
        harness.fixture.set_behaviour(silent_on(command));
        let cancellation = CancellationToken::new();
        let stop = async {
            loop {
                let reached = harness
                    .fixture
                    .commands
                    .lock()
                    .expect("commands")
                    .iter()
                    .any(|seen| seen == command);
                if reached {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            cancellation.cancel();
        };
        let (ran, ()) = tokio::join!(
            run(&harness, harness.service.clone(), cancellation.clone()),
            stop
        );
        assert!(
            matches!(ran, RunOutcome::Stopped),
            "stopped at {command}, yet {ran:?}"
        );
    }
}

#[tokio::test]
async fn a_mirror_that_stops_answering_gives_its_chunk_back() {
    let harness = Harness::start().await;
    harness
        .fixture
        .put("/pub/movie.bin", RemoteFile::new(payload()));
    harness.credential().await;
    let mirror = crate::mirror::FtpMirror::new(harness.service.clone().with_step(SHORT));
    let target = target(&harness, "/pub/movie.bin");

    harness.fixture.set_behaviour(silent_on("SIZE"));
    let refused = ends(mirror.size(&target, None)).await;
    assert_unanswered(&refused.expect_err("no size"));

    harness.fixture.set_behaviour(silent_on("RETR"));
    match ends(mirror.open_at(&target, 1000, None)).await {
        Err(failure) => assert_unanswered(&failure),
        Ok(_) => panic!("a reader without an answer"),
    }
}
