//! A provider whose own queue is full (RD-1680-01): the job waits, is handed over again by
//! itself, and ends after a day. Every step reads the row, so every test that crosses a
//! restart does it with a second service over the same database.

use std::sync::Arc;

use rd_core::{FailureKind, RemoteJobState, Timestamp};
use rd_plugin_host::extension::RemoteJobRefusal;

use super::{
    RemoteJobService, SUBMIT_UNCONFIRMED,
    tests::{Harness, MockProvider, NoHost, handle, harness, later, runners_for},
};

const FULL: &str = "torbox_jobs.queue_full";
const DAY: i64 = 86_400;

fn refused(code: &str, retry_after_seconds: Option<u64>) -> RemoteJobRefusal {
    RemoteJobRefusal {
        code: Some(code.to_owned()),
        message: "no room".to_owned(),
        category: FailureKind::Transient {
            retry_after_seconds,
        },
    }
}

/// The service after a restart: the same database and nothing else.
fn restarted(harness: &Harness, provider: &Arc<MockProvider>) -> RemoteJobService {
    RemoteJobService::detached(
        harness.database.clone(),
        std::path::PathBuf::from("no-plugins"),
        Arc::new(NoHost),
        runners_for(provider),
    )
}

fn submits(provider: &MockProvider) -> usize {
    provider
        .calls()
        .iter()
        .filter(|call| *call == "submit")
        .count()
}

/// More refusals than the two attempts a lost answer is allowed, and the job still runs. The
/// reason stands on the row meanwhile, and the account is looked at before every hand-over.
#[tokio::test]
async fn a_full_queue_is_waited_out_and_the_job_handed_over_again() {
    let provider = Arc::new(MockProvider::default());
    for _ in 0..4 {
        provider.will_submit(Err(refused(FULL, Some(900))));
    }
    provider.will_submit(Ok(handle("REMOTE01")));
    let harness = harness(&provider).await;
    let id = harness.start().await;
    let start = Timestamp::now();

    harness.sweep(start).await;
    for round in 1..=4 {
        let job = harness.job(id).await;
        assert_eq!(job.state, RemoteJobState::Submitting);
        assert_eq!(job.code.as_deref(), Some(FULL));
        assert_eq!(job.message.as_deref(), Some("no room"));
        let due = later(start, 900 * round);
        assert_eq!(job.next_poll_at, Some(due));

        let calls = provider.calls().len();
        harness.sweep(later(start, 900 * round - 1)).await;
        assert_eq!(provider.calls().len(), calls, "not before its time");
        harness.sweep(due).await;
        harness.sweep(due).await;
        assert_eq!(provider.calls()[calls..], ["adopt", "submit"]);
    }

    let job = harness.job(id).await;
    assert_eq!(job.state, RemoteJobState::Preparing);
    assert_eq!(job.remote_id.as_deref(), Some("REMOTE01"));
    assert_eq!(job.code, None);
}

#[tokio::test]
async fn the_pause_is_the_providers_up_to_an_hour() {
    for (stated, expected) in [(None, 900), (Some(1_800), 1_800), (Some(80_000), 3_600)] {
        let provider = Arc::new(MockProvider::default());
        provider.will_submit(Err(refused(FULL, stated)));
        let harness = harness(&provider).await;
        let id = harness.start().await;
        let now = Timestamp::now();
        harness.sweep(now).await;
        assert_eq!(
            harness.job(id).await.next_poll_at,
            Some(later(now, expected)),
            "{stated:?}"
        );
    }
}

/// The process ends between a repeated hand-over and its answer. The provider took the job, so
/// the next start finds it there and hands over nothing.
#[tokio::test]
async fn a_restart_after_a_wait_adopts_before_it_submits_again() {
    let provider = Arc::new(MockProvider::default());
    provider.will_submit(Err(refused(FULL, Some(900))));
    provider.will_adopt(None);
    provider.will_adopt(Some(handle("ORPHAN01")));
    let harness = harness(&provider).await;
    let id = harness.start().await;
    let now = Timestamp::now();
    harness.sweep(now).await;
    harness.sweep(later(now, 900)).await;

    // The mock has no answer for this call and panics inside it: the request is out, and the
    // sweep never sees what came back.
    let service = harness.service.clone();
    let stopped = tokio::spawn(async move { service.sweep_once(later(now, 900)).await }).await;
    assert!(stopped.is_err(), "the sweep ended inside the call");
    assert_eq!(submits(&provider), 2);

    restarted(&harness, &provider)
        .sweep_once(later(now, 901))
        .await
        .expect("sweep");
    let job = harness.job(id).await;
    assert_eq!(job.remote_id.as_deref(), Some("ORPHAN01"));
    assert_eq!(submits(&provider), 2, "nothing is handed over twice");
}

/// The end is counted from the row, so a restart does not start it over.
#[tokio::test]
async fn the_wait_ends_after_a_day_under_its_own_reason() {
    let provider = Arc::new(MockProvider::default());
    for _ in 0..3 {
        provider.will_submit(Err(refused(FULL, Some(900))));
    }
    let harness = harness(&provider).await;
    let id = harness.start().await;
    let created = harness.job(id).await.created_at;
    harness.sweep(later(created, 1)).await;

    let service = restarted(&harness, &provider);
    for _ in 0..2 {
        service
            .sweep_once(later(created, DAY - 60))
            .await
            .expect("sweep");
    }
    assert_eq!(harness.job(id).await.state, RemoteJobState::Submitting);

    let service = restarted(&harness, &provider);
    for _ in 0..2 {
        service
            .sweep_once(later(created, DAY + 900))
            .await
            .expect("sweep");
    }
    let job = harness.job(id).await;
    assert_eq!(job.state, RemoteJobState::Failed);
    assert_eq!(job.code.as_deref(), Some("remote_job.queue_stayed_full"));
    assert_eq!(job.next_poll_at, None);
    assert_eq!(submits(&provider), 3);
}

/// A refusal that says something else is counted as always: two attempts, then the end.
#[tokio::test]
async fn another_refusal_after_the_wait_keeps_the_two_attempts() {
    let provider = Arc::new(MockProvider::default());
    provider.will_submit(Err(refused(FULL, Some(900))));
    provider.will_submit(Err(refused("mock.busy", Some(30))));
    provider.will_submit(Err(refused("mock.busy", Some(30))));
    let harness = harness(&provider).await;
    let id = harness.start().await;
    let now = Timestamp::now();
    for step in 0..12 {
        harness.sweep(later(now, 1_000 * step)).await;
    }
    let job = harness.job(id).await;
    assert_eq!(job.state, RemoteJobState::Failed);
    assert_eq!(job.code.as_deref(), Some(SUBMIT_UNCONFIRMED));
    assert_eq!(submits(&provider), 3);
}

/// TorBox counts create calls per hour and refuses the ones above it. Nothing was created, so
/// the wait goes on under its reason, and no attempt is used up.
#[tokio::test]
async fn too_many_requests_during_the_wait_uses_up_no_attempt() {
    let provider = Arc::new(MockProvider::default());
    provider.will_submit(Err(refused(FULL, Some(900))));
    for _ in 0..3 {
        provider.will_submit(Err(refused("torbox_jobs.rate_limited", Some(60))));
    }
    provider.will_submit(Ok(handle("REMOTE01")));
    let harness = harness(&provider).await;
    let id = harness.start().await;
    let now = Timestamp::now();
    harness.sweep(now).await;
    for round in 1..=4 {
        let job = harness.job(id).await;
        assert_eq!(job.state, RemoteJobState::Submitting);
        assert_eq!(job.code.as_deref(), Some(FULL));
        // Asking again within the hour that is spent would only be refused again.
        assert_eq!(job.next_poll_at, Some(later(now, 900 * round)));
        harness.sweep(later(now, 900 * round)).await;
        harness.sweep(later(now, 900 * round)).await;
    }
    assert_eq!(harness.job(id).await.remote_id.as_deref(), Some("REMOTE01"));
    assert_eq!(submits(&provider), 5);
}

/// The look before the next hand-over fails, works the next time, and then the answer to the
/// hand-over is lost: the provider is still asked what it holds.
#[tokio::test]
async fn a_failed_look_does_not_end_the_wait() {
    let provider = Arc::new(MockProvider::default());
    provider.will_submit(Err(refused(FULL, Some(900))));
    provider
        .adopts
        .lock()
        .expect("adopts")
        .push_back(Err(refused("mock.busy", Some(30))));
    provider.will_adopt(None);
    provider.will_adopt(Some(handle("ORPHAN01")));
    let harness = harness(&provider).await;
    let id = harness.start().await;
    let now = Timestamp::now();
    harness.sweep(now).await;
    harness.sweep(later(now, 900)).await;
    let job = harness.job(id).await;
    assert_eq!(job.code.as_deref(), Some(FULL), "the reason stays");
    assert_eq!(job.next_poll_at, Some(later(now, 930)));
    harness.sweep(later(now, 930)).await;

    // As above: the mock panics inside a call it has no answer for.
    let service = harness.service.clone();
    let stopped = tokio::spawn(async move { service.sweep_once(later(now, 930)).await }).await;
    assert!(stopped.is_err(), "the sweep ended inside the call");
    harness.sweep(later(now, 931)).await;
    assert_eq!(harness.job(id).await.remote_id.as_deref(), Some("ORPHAN01"));
    assert_eq!(submits(&provider), 2);
}

/// A look that keeps failing does not keep the job past its day.
#[tokio::test]
async fn a_look_that_fails_after_a_day_ends_the_wait() {
    let provider = Arc::new(MockProvider::default());
    provider.will_submit(Err(refused(FULL, Some(900))));
    provider
        .adopts
        .lock()
        .expect("adopts")
        .push_back(Err(refused("mock.busy", Some(30))));
    let harness = harness(&provider).await;
    let id = harness.start().await;
    let created = harness.job(id).await.created_at;
    harness.sweep(later(created, 1)).await;
    harness.sweep(later(created, DAY)).await;
    let job = harness.job(id).await;
    assert_eq!(job.state, RemoteJobState::Failed);
    assert_eq!(job.code.as_deref(), Some("remote_job.queue_stayed_full"));
}
