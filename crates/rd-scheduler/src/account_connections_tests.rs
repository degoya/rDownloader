//! The account's connection pool (RD-1600-09).

use std::time::Duration;

use rd_core::{AccountId, DownloadId, Failure, FailureKind};

use super::{AccountConnections, says_connections_full};

fn ids(count: usize) -> Vec<DownloadId> {
    (0..count).map(|_| DownloadId::new()).collect()
}

#[test]
fn an_account_without_a_learned_limit_is_never_full_and_keeps_every_budget() {
    let book = AccountConnections::default();
    let account = AccountId::new();
    let [one, two] = ids(2).try_into().expect("two");
    book.starting(account, one);
    book.opened(account, one, 10);
    book.starting(account, two);
    assert!(!book.is_full(account));
    assert_eq!(book.share(account, 10), 10);
}

#[test]
fn a_503_while_connections_are_held_learns_the_limit_and_holds_further_files() {
    let book = AccountConnections::default();
    let account = AccountId::new();
    let [one, two, three] = ids(3).try_into().expect("three");
    for file in [one, two] {
        book.starting(account, file);
        book.opened(account, file, 10);
    }
    book.starting(account, three);
    assert!(
        book.refused(account, three),
        "two files hold 20 connections"
    );
    assert_eq!(book.learned(account), Some(20));
    assert!(
        book.is_full(account),
        "the third waits before it is resolved"
    );

    book.finished(account, one, false);
    assert!(
        !book.is_full(account),
        "a file that ends frees its connections"
    );
    book.starting(account, three);
    assert_eq!(
        book.share(account, 10),
        10,
        "the next file takes what was freed"
    );
}

#[test]
fn a_503_without_a_connection_held_is_the_hosters_own_trouble() {
    let book = AccountConnections::default();
    let account = AccountId::new();
    let file = DownloadId::new();
    book.starting(account, file);
    assert!(!book.refused(account, file));
    assert_eq!(book.learned(account), None);
    assert!(!book.is_full(account));
}

#[test]
fn files_starting_together_share_the_free_connections() {
    let book = AccountConnections::default();
    let account = AccountId::new();
    // Learn a limit of ten: one file of ten, then a refused one.
    let [first, refused] = ids(2).try_into().expect("two");
    book.starting(account, first);
    book.opened(account, first, 10);
    book.starting(account, refused);
    assert!(book.refused(account, refused));
    book.finished(account, first, false);

    let files = ids(5);
    for file in &files {
        book.starting(account, *file);
    }
    let mut held = 0;
    for file in &files {
        let share = book.share(account, 10);
        book.opened(account, *file, share);
        held += share;
    }
    assert_eq!(held, 10, "five files on ten connections use all ten");
    assert!(book.is_full(account));

    book.finished(account, files[0], false);
    let next = DownloadId::new();
    book.starting(account, next);
    assert_eq!(
        book.share(account, 10),
        2,
        "the next waiting job gets what was freed"
    );
}

#[test]
fn one_file_alone_may_use_every_connection_and_never_gets_less_than_one() {
    let book = AccountConnections::default();
    let account = AccountId::new();
    let [first, refused, alone] = ids(3).try_into().expect("three");
    book.starting(account, first);
    book.opened(account, first, 10);
    book.starting(account, refused);
    assert!(book.refused(account, refused));
    book.finished(account, first, false);

    book.starting(account, alone);
    assert_eq!(book.share(account, 10), 10);
    assert_eq!(book.share(account, 4), 4, "never more than its own budget");
    book.opened(account, alone, 10);
    let late = DownloadId::new();
    book.starting(account, late);
    assert!(book.is_full(account));
    assert_eq!(book.share(account, 10), 1, "at least one");
}

/// An account of ten connections, its limit learned; `held` holds them all.
fn learned_at_ten() -> (AccountConnections, AccountId, DownloadId) {
    let book = AccountConnections::default();
    let account = AccountId::new();
    let [held, refused] = ids(2).try_into().expect("two");
    book.starting(account, held);
    book.opened(account, held, 10);
    book.starting(account, refused);
    assert!(book.refused(account, refused));
    (book, account, held)
}

#[test]
fn a_learned_limit_lapses_after_an_hour() {
    let (book, account, _held) = learned_at_ten();
    book.age(account, Duration::from_secs(59 * 60));
    assert_eq!(book.learned(account), Some(10));
    book.age(account, Duration::from_secs(60));
    assert_eq!(book.learned(account), None, "an hour on, it is asked again");
    assert!(!book.is_full(account));
}

#[test]
fn a_file_that_completes_beyond_the_limit_unlearns_it() {
    let (book, account, _held) = learned_at_ten();
    let [failed, completed] = ids(2).try_into().expect("two");
    for file in [failed, completed] {
        book.starting(account, file);
        book.opened(account, file, 1);
    }
    book.finished(account, failed, false);
    assert_eq!(
        book.learned(account),
        Some(10),
        "a failure beyond it proves nothing"
    );
    book.finished(account, completed, true);
    assert_eq!(
        book.learned(account),
        None,
        "the account held eleven and one completed"
    );
}

#[test]
fn a_file_waits_for_a_connection_at_most_a_quarter_of_an_hour() {
    let (book, account, _held) = learned_at_ten();
    let waiting = DownloadId::new();
    book.starting(account, waiting);
    assert!(book.refused(account, waiting));
    book.age(account, Duration::from_secs(14 * 60));
    book.starting(account, waiting);
    assert!(
        book.refused(account, waiting),
        "still within the quarter hour"
    );
    book.age(account, Duration::from_secs(60));
    book.starting(account, waiting);
    assert!(
        !book.refused(account, waiting),
        "past it, the refusal counts as a failure"
    );
    book.starting(account, waiting);
    assert!(
        book.refused(account, waiting),
        "and the next wait starts afresh"
    );
}

/// RD-1630-08: a provider's own number for "too many connections" is taken like a `503`; its
/// other refusals, and another rate limit, are not.
#[test]
fn a_providers_own_answer_says_the_account_is_full_like_a_503() {
    let failure = |code: &str| {
        Failure::coded(
            FailureKind::RateLimited {
                retry_after_seconds: Some(60),
            },
            code,
            "refused",
        )
    };
    let status = |status: &str| failure("download.http_status").with_param("status", status);
    assert!(says_connections_full(&failure(
        "download.provider.too_many_connections"
    )));
    assert!(says_connections_full(&status("503 Service Unavailable")));
    assert!(!says_connections_full(&status("429 Too Many Requests")));
    for other in ["traffic_exhausted", "host_unavailable", "refused"] {
        let code = format!("download.provider.{other}");
        assert!(!says_connections_full(&failure(&code)), "{code}");
    }
}
