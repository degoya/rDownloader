use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

use super::{end_run, run_end};

/// The tray's runtime: the run goes on beside the thread that waits, as under tao.
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a runtime for the agent's run")
}

/// The session's end cancels the agent's token and comes back as soon as the run is over, long
/// before the grace period (RD-1560-41).
#[test]
fn the_session_end_cancels_the_run_and_returns_once_it_ended() {
    let runtime = runtime();
    let cancellation = CancellationToken::new();
    let (alive, run) = run_end();
    let token = cancellation.clone();
    runtime.spawn(async move {
        token.cancelled().await;
        // Winding down takes a moment, as the agent's tasks do.
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(alive);
    });

    let started = Instant::now();
    assert!(
        end_run(&cancellation, &run, Duration::from_secs(30)),
        "the run ended in time"
    );
    assert!(cancellation.is_cancelled(), "the agent was told to stop");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "returned with the run, not at the end of the grace period: {:?}",
        started.elapsed()
    );
}

/// A run that does not stop holds the end up no longer than the grace period: tao ends the
/// process after it, and Windows allows a signed-out program only a few seconds.
#[test]
fn a_run_that_does_not_stop_is_given_up_after_the_grace_period() {
    let runtime = runtime();
    let cancellation = CancellationToken::new();
    let (alive, run) = run_end();
    runtime.spawn(async move {
        let _alive = alive;
        std::future::pending::<()>().await;
    });

    let grace = Duration::from_millis(200);
    let started = Instant::now();
    assert!(
        !end_run(&cancellation, &run, grace),
        "the run is still going"
    );
    let waited = started.elapsed();
    assert!(cancellation.is_cancelled(), "the agent was told to stop");
    assert!(waited >= grace, "waited the grace period out: {waited:?}");
    assert!(
        waited < Duration::from_secs(10),
        "and no longer: {waited:?}"
    );
}

/// A run that is already over -- it failed, or panicked and dropped its half -- does not hold
/// the end up at all.
#[test]
fn a_run_that_already_ended_does_not_hold_the_end_up() {
    let cancellation = CancellationToken::new();
    let (alive, run) = run_end();
    drop(alive);
    assert!(end_run(&cancellation, &run, Duration::from_secs(30)));
    assert!(cancellation.is_cancelled());
}
