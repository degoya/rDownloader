//! Files on a broken server among those of an account.

use std::time::Duration;

use rd_core::DownloadId;

use super::{Desk, refuse_start};
use crate::account_gate::book::{COOLDOWN, Limit, RECENTLY, SETTLE_LEAST};

/// What a hoster answers for 20 seconds, 30 ms after each request, whoever is refused asking
/// again as soon as it may, as the engine does. `serves` answers for the file and the
/// connections that run. Answers how many were refused.
fn answer_late(desk: &mut Desk, serves: impl Fn(DownloadId, usize) -> bool) -> usize {
    let mut refused = 0;
    let mut sent = std::collections::VecDeque::new();
    for step in 0..2000 {
        desk.pass(Duration::from_millis(10));
        while let Some((ticket, beyond)) = desk.book.next(desk.now) {
            desk.book.ask(ticket, beyond, desk.now);
            // Answers come one after the other, not all at once.
            sent.push_back((step + 3 + sent.len(), ticket));
        }
        while sent.front().is_some_and(|(due, _)| *due <= step) {
            let (_, ticket) = sent.pop_front().expect("sent");
            let file = desk.book.asking[&ticket].download;
            if serves(file, desk.book.open_total()) {
                desk.book.accepted(ticket, desk.now);
            } else {
                desk.book.refused(ticket, desk.now);
                refused += 1;
                desk.wait(file, 1);
            }
        }
    }
    refused
}

#[test]
fn a_refusal_with_nothing_running_teaches_nothing_and_one_file_finds_out() {
    let mut desk = Desk::new();
    let (first, second, third) = (DownloadId::new(), DownloadId::new(), DownloadId::new());
    let refuse = |desk: &mut Desk, file| {
        let attempt = desk.book.admit(file, 5, desk.now).expect("may ask");
        assert!(!desk.book.start_refused(file, desk.now));
        desk.book.attempt_ended(file, attempt);
        desk.pass(Duration::from_millis(1));
    };
    refuse(&mut desk, first);
    assert_eq!(desk.book.limit, None);
    assert!(!desk.book.others_hold(first, desk.now), "its own trouble");
    refuse(&mut desk, second);
    assert!(
        desk.book.admit(third, 5, desk.now).is_none(),
        "two in a row: nobody asks now"
    );
    desk.pass(COOLDOWN);
    assert!(desk.book.admit(third, 5, desk.now).is_some());
    assert!(
        desk.book.admit(first, 5, desk.now).is_none(),
        "one at a time"
    );
}

#[test]
fn a_file_on_a_broken_server_leaves_the_accounts_limit_alone() {
    for limit in [Some(10), None] {
        let mut desk = limit.map_or_else(Desk::new, Desk::knowing);
        let serves = limit.unwrap_or(usize::MAX);
        let (runs, broken) = (DownloadId::new(), DownloadId::new());
        desk.wait(runs, 6);
        desk.serve(serves);
        for _ in 0..20 {
            refuse_start(&mut desk, broken);
            assert_eq!(desk.book.cooling(desk.now), None, "nobody waits for it");
            desk.pass(SETTLE_LEAST * 2);
            desk.wait(runs, 1);
            assert_eq!(desk.serve(serves), 0);
            assert_eq!(desk.open(runs), 7, "the others get what they ask for");
            assert_eq!(desk.book.limit.map(|limit| limit.value), limit);
            desk.end(runs);
            desk.pass(Duration::from_secs(5));
        }
        assert!(desk.book.its_own_trouble(broken), "an attempt like any");
        assert_eq!(desk.book.settle_time(), SETTLE_LEAST);
        assert!(!desk.book.its_own_trouble(runs));
    }
}

#[test]
fn whoever_is_refused_never_asks_in_a_wave() {
    for struck in [0, 1, 2, 3] {
        for case in ["nobody", "one file", "a full account"] {
            let mut desk = Desk::new();
            let files: Vec<_> = (0..5).map(|_| DownloadId::new()).collect();
            for file in &files {
                desk.book.admit(*file, 5, desk.now).expect("starts");
                desk.wait(*file, 10);
            }
            // Refused before while others were served.
            for _ in 0..struck {
                for file in &files[1..] {
                    desk.book.suspect(*file, desk.now, None);
                    desk.book.refused_again(*file, desk.now);
                }
                desk.pass(Duration::from_millis(1));
                assert!(desk.book.settles_doubt(files[0], desk.now, 1));
            }
            let refused = answer_late(&mut desk, |file, open| match case {
                "nobody" => false,
                "one file" => file == files[0],
                _ => open < 10,
            });
            assert!(refused <= 60, "{refused} refused, {struck}, {case}");
        }
    }
}

#[test]
fn many_files_on_a_broken_server_leave_an_account_without_a_limit_alone() {
    let mut desk = Desk::new();
    let runs = DownloadId::new();
    desk.wait(runs, 20);
    desk.serve(usize::MAX);
    let broken: Vec<_> = (0..5).map(|_| DownloadId::new()).collect();
    for file in &broken {
        desk.book.start_refused(*file, desk.now);
        desk.pass(Duration::from_millis(1));
    }
    desk.wait(runs, 20);
    desk.pass(SETTLE_LEAST);
    assert_eq!(desk.serve(usize::MAX), 0);
    assert_eq!(desk.open(runs), 40);
    assert_eq!(desk.book.limit, None);
    assert!(broken.iter().all(|file| desk.book.alone(*file) == 1));
}

#[test]
fn a_limit_learned_from_broken_files_goes_once_others_are_served_beyond_their_refusals() {
    let mut desk = Desk::new();
    let healthy: Vec<_> = (0..3).map(|_| DownloadId::new()).collect();
    let broken: Vec<_> = (0..3).map(|_| DownloadId::new()).collect();
    for file in &healthy {
        desk.wait(*file, 1);
    }
    desk.serve(usize::MAX);
    for file in &broken {
        desk.pass(Duration::from_millis(1));
        desk.book.start_refused(*file, desk.now);
    }
    assert_eq!(desk.book.limit.map(|limit| limit.value), Some(3));
    // Two of the files end; the broken ones are refused with one connection left, where more
    // ran before, and the next files are served.
    desk.end(healthy[0]);
    desk.end(healthy[1]);
    desk.pass(RECENTLY);
    for file in &broken {
        desk.book.start_refused(*file, desk.now);
    }
    desk.pass(COOLDOWN);
    desk.wait(DownloadId::new(), 1);
    desk.serve(usize::MAX);
    assert_eq!(desk.book.limit, None);
    assert!(broken.iter().all(|file| desk.book.alone(*file) == 1));
}

#[test]
fn among_refused_files_the_one_refused_least_comes_first() {
    let mut desk = Desk::new();
    let (broken, healthy) = (DownloadId::new(), DownloadId::new());
    refuse_start(&mut desk, broken);
    for _ in 0..3 {
        desk.pass(COOLDOWN * 2);
        refuse_start(&mut desk, broken);
    }
    refuse_start(&mut desk, healthy);
    desk.pass(COOLDOWN * 2);
    assert!(desk.book.admit(broken, 5, desk.now).is_some(), "alone");
    refuse_start(&mut desk, broken);
    desk.book.attempt_ended(broken, desk.book.attempts);
    desk.book.wants(healthy, desk.now);
    desk.pass(Duration::from_secs(3));
    desk.book.wants(healthy, desk.now);
    assert!(desk.book.admit(broken, 5, desk.now).is_none());
    assert!(desk.book.admit(healthy, 5, desk.now).is_some());
}

#[test]
fn files_nobody_served_stop_nobody_while_the_hoster_serves() {
    let mut desk = Desk::knowing(3);
    let broken: Vec<_> = (0..3).map(|_| DownloadId::new()).collect();
    for _ in 0..5 {
        let healthy = DownloadId::new();
        assert!(desk.book.admit(healthy, 5, desk.now).is_some());
        desk.wait(healthy, 1);
        assert_eq!(desk.serve(3), 0);
        desk.end(healthy);
        for file in &broken {
            refuse_start(&mut desk, *file);
        }
        assert_eq!(desk.book.cooling(desk.now), None);
        desk.pass(SETTLE_LEAST * 2);
    }
}

#[test]
fn a_new_file_does_not_wait_for_one_that_was_refused() {
    let mut desk = Desk::new();
    let (broken, more, healthy) = (DownloadId::new(), DownloadId::new(), DownloadId::new());
    refuse_start(&mut desk, broken);
    refuse_start(&mut desk, more);
    desk.pass(COOLDOWN);
    assert!(desk.book.admit(broken, 5, desk.now).is_some());
    assert!(desk.book.admit(more, 5, desk.now).is_none(), "one of them");
    assert!(desk.book.admit(healthy, 5, desk.now).is_some());
}

#[test]
fn a_file_refused_at_the_real_limit_is_believed_after_one_question() {
    let mut desk = Desk::new();
    let (runs, starts) = (DownloadId::new(), DownloadId::new());
    desk.wait(runs, 4);
    desk.serve(4);
    refuse_start(&mut desk, starts);
    desk.wait(runs, 3);
    desk.pass(SETTLE_LEAST);
    assert_eq!(desk.serve(4), 1, "one question");
    assert_eq!(
        desk.book.limit,
        Some(Limit {
            value: 4,
            confirmed: true
        })
    );
    desk.pass(SETTLE_LEAST);
    assert_eq!(desk.serve(4), 0);
    assert_eq!(desk.book.alone(starts), 0);
}

#[test]
fn a_file_on_a_broken_server_does_not_lengthen_the_wait_for_the_others() {
    let mut desk = Desk::new();
    let broken = DownloadId::new();
    // Refused while the links of others were looked at, so that nobody is ever served beyond that.
    for _ in 0..4 {
        desk.book.looked_at(desk.now);
    }
    refuse_start(&mut desk, broken);
    desk.wait(DownloadId::new(), 3);
    desk.serve(3);
    desk.book.limit = Some(Limit {
        value: 3,
        confirmed: false,
    });
    // Small files come and go: the first served where nobody ran forgives the broken one, which
    // is refused again while one runs and another has just ended.
    for _ in 0..20 {
        for file in desk.book.open.keys().copied().collect::<Vec<_>>() {
            for _ in 0..desk.open(file) {
                desk.book.closed(file, desk.now);
            }
        }
        desk.pass(RECENTLY);
        let ends = DownloadId::new();
        for file in [DownloadId::new(), ends] {
            desk.wait(file, 1);
            desk.serve(3);
        }
        desk.book.closed(ends, desk.now);
        refuse_start(&mut desk, broken);
        assert_eq!(desk.book.settle_time(), SETTLE_LEAST);
    }
}
