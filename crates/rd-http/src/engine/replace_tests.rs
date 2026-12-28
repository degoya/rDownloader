//! A connection that becomes slow for good is replaced once (RD-1710-03), against the server of
//! `replace_bed.rs`.

use std::{
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use tokio_util::sync::CancellationToken;

use crate::{AccountGates, DownloadOutcome, HttpDownloadError, PaceBook, PaceEventKind, PaceRules};

#[path = "replace_bed.rs"]
mod bed;
use bed::{Bed, FAST, Manner, SIZE, SLOW_RATE, rules};

#[tokio::test]
async fn a_connection_that_became_slow_is_replaced_and_the_file_is_whole() {
    let bed = Bed::new(Manner::FirstSlows, rules(), 1).await;
    let began = Instant::now();
    assert_eq!(
        bed.run(None).await.expect("done"),
        DownloadOutcome::Complete
    );

    bed.assert_whole();
    assert_eq!(bed.connections(), 2, "one new connection");
    let most = bed.server.most.load(Ordering::SeqCst);
    assert_eq!(most, 1, "the old one was closed first");
    let asked = bed.server.asked.lock().expect("lock").clone();
    assert!(asked[1] >= FAST, "it goes on where it was: {asked:?}");
    let rest_at_the_slow_rate = (SIZE - FAST) as f64 / SLOW_RATE;
    assert!(began.elapsed().as_secs_f64() < rest_at_the_slow_rate / 2.0);
    let report = bed.book.report();
    let replaced = report.connections.iter().find_map(|row| row.replaces);
    assert_eq!(replaced, Some(report.connections[0].number), "{report:?}");
    assert_eq!(bed.happened(PaceEventKind::ConnectionReplaced), 1);
}

#[tokio::test]
async fn switched_off_nothing_is_replaced_and_the_reason_is_still_known() {
    let bed = Bed::new(Manner::FirstSlows, rules(), 1).await;
    bed.book.set_replaces(false);
    let watching = bed.book.clone();
    let id = bed.id;
    let seen = tokio::spawn(async move {
        loop {
            if let Some(reason) = watching.reasons().get(&id) {
                return *reason;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    let outcome = bed.run_for(Duration::from_secs(6)).await.expect("paused");
    assert_eq!(outcome, DownloadOutcome::Paused);
    assert_eq!(bed.connections(), 1);
    let seen = tokio::time::timeout(Duration::from_secs(1), seen).await;
    let reason = seen.expect("a reason").expect("watched");
    assert_eq!(reason, crate::SlowReason::Hoster);
}

/// The hoster slows down every connection after the same amount: that is its limit, and the one
/// attempt is the last.
#[tokio::test]
async fn a_limit_the_hoster_means_is_accepted_after_one_attempt() {
    let bed = Bed::new(Manner::EachSlows, rules(), 1).await;
    let outcome = bed.run_for(Duration::from_secs(8)).await.expect("paused");
    assert_eq!(outcome, DownloadOutcome::Paused, "the last third is slow");
    assert_eq!(bed.connections(), 2);
    assert_eq!(bed.happened(PaceEventKind::HosterLimitAccepted), 1);
}

#[tokio::test]
async fn a_new_connection_that_is_no_faster_is_the_only_one() {
    let bed = Bed::new(Manner::SlowForGood, rules(), 1).await;
    let outcome = bed.run_for(Duration::from_secs(8)).await.expect("paused");
    assert_eq!(outcome, DownloadOutcome::Paused);
    assert_eq!(bed.connections(), 2);
    assert_eq!(bed.happened(PaceEventKind::ReplacementDidNotHelp), 1);
}

#[tokio::test]
async fn a_server_that_still_counts_the_old_connection_is_asked_once_more() {
    let bed = Bed::new(Manner::Refuses(503, 1), rules(), 1).await;
    assert_eq!(
        bed.run(None).await.expect("done"),
        DownloadOutcome::Complete
    );
    bed.assert_whole();
    assert_eq!(bed.server.asked.lock().expect("lock").len(), 3);
}

/// The link does not work a second time: the attempt ends like a broken connection, nothing that
/// was fetched is lost, and this hoster is never asked again.
#[tokio::test]
async fn a_refused_link_ends_the_attempts_at_this_hoster() {
    let bed = Bed::new(Manner::Refuses(403, 1), rules(), 1).await;
    let error = bed.run(None).await.expect_err("refused");
    let HttpDownloadError::Failure(failure) = &error else {
        panic!("{error:?}");
    };
    assert!(
        matches!(failure.category, rd_core::FailureKind::Transient { .. }),
        "the account is not to blame: {failure:?}"
    );
    let left = bed.book.left_alone();
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0].0, "hoster");

    // The next attempt goes on from what was recorded.
    let kept = bed.recorded.0.lock().expect("lock").values().sum::<u64>();
    assert!(kept >= FAST, "{kept}");
    assert_eq!(
        bed.run(None).await.expect("done"),
        DownloadOutcome::Complete
    );
    bed.assert_whole();
    let sent = bed.server.sent.load(Ordering::SeqCst);
    assert!(sent < SIZE + SIZE / 4, "fetched twice: {sent}");
}

/// Stopped between the end of the old connection and the start of the new one, then started again.
#[tokio::test]
async fn a_pause_in_the_middle_of_a_replacement_loses_nothing() {
    let slow_to_open = PaceRules {
        waits: [Duration::from_secs(30), Duration::from_secs(30)],
        ..rules()
    };
    let mut bed = Bed::new(Manner::FirstSlows, slow_to_open, 1).await;
    let (book, stop) = (bed.book.clone(), bed.cancellation.clone());
    let server = Arc::clone(&bed.server);
    let stopping = tokio::spawn(async move {
        let replaced = |book: &PaceBook| {
            let events = book.report().events;
            events
                .iter()
                .any(|row| row.event == PaceEventKind::ConnectionReplaced)
        };
        while !replaced(&book) || server.open.load(Ordering::SeqCst) > 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        stop.cancel();
    });
    let outcome = tokio::time::timeout(Duration::from_secs(20), bed.run(None)).await;
    let outcome = outcome
        .expect("the pause waited for the new connection")
        .expect("paused");
    assert_eq!(outcome, DownloadOutcome::Paused);
    stopping.await.expect("stopped it");
    let kept = bed.recorded.0.lock().expect("lock").values().sum::<u64>();
    assert!(kept <= bed.server.sent.load(Ordering::SeqCst), "{kept}");
    assert!(kept >= FAST, "{kept}");

    bed.cancellation = CancellationToken::new();
    assert_eq!(
        bed.run(None).await.expect("done"),
        DownloadOutcome::Complete
    );
    bed.assert_whole();
}

#[tokio::test]
async fn a_speed_limit_is_not_a_slow_connection() {
    let bed = Bed::new(Manner::FirstSlows, rules(), 1).await;
    let limits = bed.limits.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(600)).await;
        limits.set_manual_limit(Some(120 * 1024));
    });
    bed.run_for(Duration::from_secs(5)).await.expect("paused");
    assert_eq!(bed.connections(), 1);
    assert!(bed.book.reasons().is_empty());
}

/// The new connection sits in the old one's seat, beside the file's other one.
#[tokio::test]
async fn an_account_never_holds_more_connections_than_before() {
    let bed = Bed::new(Manner::FirstSlows, rules(), 2).await;
    let account = rd_core::AccountId::new();
    let gates = AccountGates::default();
    let outcome = bed.run(Some(gates.gate(account, bed.id))).await;
    assert_eq!(outcome.expect("done"), DownloadOutcome::Complete);
    bed.assert_whole();
    assert_eq!(bed.happened(PaceEventKind::ConnectionReplaced), 1);
    assert_eq!(bed.connections(), 3, "two chunks and one new connection");
    assert_eq!(bed.server.most.load(Ordering::SeqCst), 2);
    let report = &gates.report()[0];
    assert_eq!((report.open, report.unanswered), (0, 0), "{report:?}");
    assert_eq!(report.limit, None, "nothing was refused: {report:?}");
}

/// Refused twice for want of a place: the ordinary way takes over, nobody asks a third time at
/// once, and the link is as good as before.
#[tokio::test]
async fn a_server_without_a_place_is_asked_twice_and_keeps_its_link() {
    let bed = Bed::new(Manner::Refuses(503, 2), rules(), 1).await;
    let gates = AccountGates::default();
    let gate = gates.gate(rd_core::AccountId::new(), bed.id);
    let error = bed.run(Some(gate)).await.expect_err("refused");
    assert!(super::failure::is_connection_refused(&error), "{error:?}");
    assert_eq!(bed.server.asked.lock().expect("lock").len(), 3);
    assert!(bed.link_holds.load(Ordering::SeqCst));
    assert!(bed.book.left_alone().is_empty());
    assert_eq!(bed.happened(PaceEventKind::ReplacementDidNotHelp), 1);
    let report = &gates.report()[0];
    assert_eq!((report.open, report.limit), (0, None), "{report:?}");
}

/// A busy server says when to ask again. That is kept, and it is no refusal of the link.
#[tokio::test]
async fn a_busy_server_keeps_its_own_time() {
    let bed = Bed::new(Manner::Refuses(429, 9), rules(), 1).await;
    let error = bed.run(None).await.expect_err("busy");
    let HttpDownloadError::Failure(failure) = &error else {
        panic!("{error:?}");
    };
    let wait = rd_core::FailureKind::RateLimited {
        retry_after_seconds: Some(600),
    };
    assert_eq!(failure.category, wait);
    assert_eq!(bed.server.asked.lock().expect("lock").len(), 2, "one try");
    assert!(bed.book.left_alone().is_empty());
    assert!(bed.link_holds.load(Ordering::SeqCst));
}

/// Anything is faster than a connection that sends nothing: that alone is no help.
#[tokio::test]
async fn a_silent_connection_is_not_outdone_by_a_slow_one() {
    let bed = Bed::new(Manner::FallsSilent, rules(), 1).await;
    let outcome = bed.run_for(Duration::from_secs(6)).await.expect("paused");
    assert_eq!(outcome, DownloadOutcome::Paused);
    assert_eq!(bed.connections(), 2);
    assert_eq!(bed.happened(PaceEventKind::ReplacementHelped), 0);
    assert_eq!(bed.happened(PaceEventKind::ReplacementDidNotHelp), 1);
}

/// What a provider answers in place of the file is judged like a status.
#[test]
fn a_providers_refusal_is_the_links_not_the_accounts() {
    use rd_core::{Failure, FailureKind};
    let provider = |kind, code: &str| HttpDownloadError::from(Failure::coded(kind, code, "no"));
    for refused in [
        provider(
            FailureKind::AccountInvalid,
            "download.provider.credentials_refused",
        ),
        provider(FailureKind::Permanent, "download.provider.refused"),
        provider(FailureKind::Offline, "download.provider.file_offline"),
        provider(FailureKind::Permanent, rd_core::CODE_INTERNAL_ADDRESS),
        HttpDownloadError::RemoteChanged,
    ] {
        assert!(refused.refuses_the_link(), "{refused:?}");
    }
    let later = FailureKind::Transient {
        retry_after_seconds: Some(300),
    };
    let busy = provider(later, "download.provider.host_unavailable");
    assert!(busy.is_an_answer() && !busy.refuses_the_link());
    let gone = provider(FailureKind::Offline, "download.network_failed");
    assert!(!gone.is_an_answer() && !gone.refuses_the_link());
}
