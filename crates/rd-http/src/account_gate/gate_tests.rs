//! Whatever ends a connection or an attempt gives its seat back.

use std::time::Duration;

use rd_core::{AccountId, DownloadId};
use url::Url;

use super::{AccountGates, Seat};
use crate::HostLimits;

fn url() -> Url {
    "https://files.test/file".parse().expect("url")
}

struct Desk {
    gates: AccountGates,
    hosts: HostLimits,
    account: AccountId,
}

impl Desk {
    fn new(per_host: usize) -> Self {
        Self {
            gates: AccountGates::default(),
            hosts: HostLimits::new(per_host),
            account: AccountId::new(),
        }
    }

    async fn seat(&self, download: DownloadId) -> Seat {
        self.gates
            .gate(self.account, download)
            .enter(&self.hosts, &url(), || true)
            .await
            .expect("no failure")
            .expect("needed")
    }

    /// Open connections, unanswered requests and waiting chunks.
    fn counted(&self) -> (usize, usize, usize) {
        let report = self.gates.report();
        let account = report.first().expect("account");
        (account.open, account.unanswered, account.waiting_chunks)
    }
}

#[tokio::test]
async fn a_seat_is_free_again_however_its_connection_ends() {
    let desk = Desk::new(0);
    let file = DownloadId::new();
    let mut seat = desk.seat(file).await;
    seat.accepted();
    assert_eq!(desk.counted(), (1, 0, 0));
    drop(seat);
    assert_eq!(desk.counted(), (0, 0, 0));

    let seat = desk.seat(file).await;
    assert_eq!(desk.counted(), (0, 1, 0));
    drop(seat);
    assert_eq!(desk.counted(), (0, 0, 0), "given up before the answer");

    let mut seat = desk.seat(file).await;
    seat.refused();
    drop(seat);
    assert_eq!(desk.counted(), (0, 0, 0));
}

#[tokio::test]
async fn a_task_that_panics_or_is_stopped_gives_its_seat_back() {
    let desk = Desk::new(0);
    let mut seat = desk.seat(DownloadId::new()).await;
    let crashed = tokio::spawn(async move {
        seat.accepted();
        panic!("on purpose");
    });
    assert!(crashed.await.is_err());
    assert_eq!(desk.counted(), (0, 0, 0));

    let mut seat = desk.seat(DownloadId::new()).await;
    let stopped = tokio::spawn(async move {
        seat.accepted();
        std::future::pending::<()>().await;
    });
    while desk.counted().0 == 0 {
        tokio::task::yield_now().await;
    }
    stopped.abort();
    assert!(stopped.await.is_err());
    assert_eq!(desk.counted(), (0, 0, 0));
}

#[tokio::test]
async fn a_request_waits_for_its_host_and_leaves_no_trace_when_dropped() {
    let desk = Desk::new(1);
    let file = DownloadId::new();
    let mut seat = desk.seat(file).await;
    seat.accepted();
    let waited = tokio::time::timeout(Duration::from_millis(50), desk.seat(file)).await;
    assert!(waited.is_err(), "the host has one connection");
    assert_eq!(desk.counted(), (1, 0, 0));
    drop(seat);
    desk.seat(file).await;
}

#[tokio::test]
async fn a_request_ends_once_nothing_is_left_to_fetch() {
    let desk = Desk::new(1);
    let file = DownloadId::new();
    let _held = desk.seat(file).await;
    let left = std::sync::atomic::AtomicBool::new(true);
    let gate = desk.gates.gate(desk.account, file);
    let url = url();
    let waits = gate.enter(&desk.hosts, &url, || {
        left.swap(false, std::sync::atomic::Ordering::SeqCst)
    });
    assert!(waits.await.expect("no failure").is_none());
}

#[tokio::test]
async fn a_starting_file_leaves_with_its_attempt() {
    let desk = Desk::new(0);
    let (runs, starts) = (DownloadId::new(), DownloadId::new());
    let mut seat = desk.seat(runs).await;
    seat.accepted();
    // The account is full at the one connection that runs.
    let starting = desk.gates.admit(desk.account, starts, 5).expect("unknown");
    let wait = desk.gates.turned_away(desk.account, starts, true);
    assert!(wait.is_some_and(|wait| wait >= Duration::from_secs(2)));
    drop(starting);
    assert!(desk.gates.admit(desk.account, starts, 5).is_none());
    let report = &desk.gates.report()[0];
    assert_eq!((report.limit, report.refusals), (Some(1), 1));
}

#[tokio::test]
async fn two_accounts_know_nothing_of_each_other() {
    let desk = Desk::new(0);
    let (one, other) = (DownloadId::new(), DownloadId::new());
    let mut seat = desk.seat(one).await;
    seat.accepted();
    let _starting = desk.gates.admit(desk.account, other, 5);
    assert!(desk.gates.turned_away(desk.account, other, true).is_some());
    assert!(desk.gates.admit(desk.account, other, 5).is_none());
    assert!(desk.gates.admit(AccountId::new(), other, 5).is_some());
}

/// The new connection in place of a slow one found no place: its seat is free, no limit is
/// learned from it, and nobody asks for a while.
#[tokio::test]
async fn a_connection_that_was_not_replaced_teaches_no_limit() {
    let desk = Desk::new(0);
    let (slow, fast) = (DownloadId::new(), DownloadId::new());
    let mut gone = desk.seat(slow).await;
    gone.accepted();
    let mut stays = desk.seat(fast).await;
    stays.accepted();
    assert_eq!(desk.counted(), (2, 0, 0));

    gone.not_replaced();
    assert_eq!(desk.counted(), (1, 0, 0));
    assert_eq!(desk.gates.report()[0].limit, None);
    let again = tokio::time::timeout(Duration::from_millis(600), desk.seat(slow)).await;
    assert!(again.is_err(), "asked again at once");
    drop(stays);
}
