use std::time::{Duration, Instant};

use rd_core::DownloadId;

use super::{Book, COOLDOWN, Limit, RAISE, RECENTLY, REMEMBERED, SETTLE_LEAST};

/// A book with a clock of its own.
struct Desk {
    book: Book,
    now: Instant,
    tickets: u64,
}

impl Desk {
    fn new() -> Self {
        Self {
            book: Book::default(),
            now: Instant::now(),
            tickets: 0,
        }
    }

    /// An account known to be full at `limit`, long enough ago for nothing to be left of it but
    /// the number.
    fn knowing(limit: usize) -> Self {
        let mut desk = Self::new();
        desk.book.limit = Some(Limit {
            value: limit,
            confirmed: true,
        });
        desk
    }

    /// A connection of `download` ends, long enough ago for the hoster to know.
    fn end(&mut self, download: DownloadId) {
        self.book.closed(download, self.now);
        self.pass(SETTLE_LEAST);
    }

    fn pass(&mut self, time: Duration) {
        self.now += time;
        self.book.tidy(self.now);
    }

    /// `download` waits for `count` connections.
    fn wait(&mut self, download: DownloadId, count: usize) {
        for _ in 0..count {
            self.tickets += 1;
            self.now += Duration::from_nanos(1);
            self.book.wait(self.tickets, download, self.now);
        }
    }

    /// Everybody who may ask now does; answers the tickets, the ones beyond the limit apart.
    fn ask(&mut self) -> (Vec<u64>, Vec<u64>) {
        let (mut within, mut beyond) = (Vec::new(), Vec::new());
        while let Some((ticket, past)) = self.book.next(self.now) {
            self.book.ask(ticket, past, self.now);
            if past { &mut beyond } else { &mut within }.push(ticket);
        }
        (within, beyond)
    }

    /// The hoster has `limit` connections: whoever asks is served or refused, until nobody asks.
    fn serve(&mut self, limit: usize) -> usize {
        let mut refused = 0;
        loop {
            let (within, beyond) = self.ask();
            if within.is_empty() && beyond.is_empty() {
                return refused;
            }
            self.now += Duration::from_millis(1);
            for ticket in within.into_iter().chain(beyond) {
                if self.book.open_total() < limit {
                    self.book.accepted(ticket, self.now);
                } else {
                    self.book.refused(ticket, self.now);
                    refused += 1;
                }
            }
        }
    }

    fn open(&self, download: DownloadId) -> usize {
        self.book.open.get(&download).copied().unwrap_or(0)
    }
}

/// `broken` starts, is refused and goes back to the queue.
fn refuse_start(desk: &mut Desk, broken: DownloadId) {
    if let Some(attempt) = desk.book.admit(broken, 5, desk.now) {
        desk.pass(Duration::from_millis(1));
        desk.book.start_refused(broken, desk.now);
        desk.book.attempt_ended(broken, attempt);
    }
    desk.pass(Duration::from_millis(1));
}

#[test]
fn a_burst_of_refusals_teaches_what_ran_and_counts_once() {
    let mut desk = Desk::new();
    let files = [DownloadId::new(), DownloadId::new(), DownloadId::new()];
    for file in files {
        desk.wait(file, 10);
    }
    let refused = desk.serve(10);
    assert!((1..=5).contains(&refused), "a few, not a wave: {refused}");
    assert_eq!(desk.book.limit.map(|limit| limit.value), Some(10));
    assert_eq!(desk.book.open_total(), 10);
    for file in files {
        assert!(desk.open(file) >= 3, "shared out evenly");
    }
    assert_eq!(desk.serve(10), 0, "nobody asks for one more");
    desk.end(files[0]);
    assert_eq!(desk.serve(10), 0);
    assert_eq!(desk.book.open_total(), 10, "the next one follows");
}

#[test]
fn an_account_without_a_limit_opens_everything() {
    let mut desk = Desk::new();
    for _ in 0..10 {
        desk.wait(DownloadId::new(), 10);
    }
    assert_eq!(desk.serve(usize::MAX), 0);
    assert_eq!(desk.book.open_total(), 100);
    assert_eq!(desk.book.limit, None);
}

#[test]
fn a_silent_server_holds_the_other_requests_back_for_a_moment_only() {
    let mut desk = Desk::new();
    desk.wait(DownloadId::new(), 10);
    assert_eq!(desk.ask().0.len(), 4);
    desk.pass(Duration::from_secs(3));
    assert_eq!(desk.ask().0.len(), 4);
}

#[test]
fn a_free_seat_goes_to_a_file_without_a_connection_first() {
    let mut desk = Desk::knowing(4);
    let (big, small) = (DownloadId::new(), DownloadId::new());
    desk.wait(big, 10);
    desk.serve(4);
    assert_eq!(desk.open(big), 4);
    desk.wait(small, 1);
    assert!(!desk.book.goes_on(big, desk.now), "it leaves one seat");
    desk.end(big);
    desk.serve(4);
    assert_eq!((desk.open(big), desk.open(small)), (3, 1));
    assert!(desk.book.goes_on(big, desk.now), "nobody else waits");
}

#[test]
fn a_running_file_keeps_its_last_connection_and_comes_before_a_queued_one() {
    let mut desk = Desk::knowing(1);
    let (runs, queued) = (DownloadId::new(), DownloadId::new());
    desk.wait(runs, 2);
    desk.serve(1);
    assert!(!desk.book.admit(queued, 5, desk.now).is_some());
    assert!(desk.book.goes_on(runs, desk.now));
    desk.end(runs);
    assert!(
        !desk.book.admit(queued, 5, desk.now).is_some(),
        "the running file still wants a connection"
    );
    desk.serve(1);
    assert_eq!(desk.open(runs), 1);
}

#[test]
fn a_queued_file_starts_with_the_next_seat_and_keeps_it() {
    let mut desk = Desk::knowing(3);
    let (big, queued) = (DownloadId::new(), DownloadId::new());
    desk.wait(big, 10);
    desk.serve(3);
    assert!(!desk.book.admit(queued, 5, desk.now).is_some());
    assert!(!desk.book.goes_on(big, desk.now));
    desk.end(big);
    assert_eq!(desk.serve(3), 0);
    assert_eq!(desk.open(big), 2, "the seat waits for the queued file");
    assert!(desk.book.admit(queued, 5, desk.now).is_some());
    assert_eq!(desk.serve(3), 0);
    assert_eq!(desk.open(big), 2, "kept while its link is made");
    desk.wait(queued, 4);
    desk.serve(3);
    assert_eq!((desk.open(big), desk.open(queued)), (2, 1));
}

#[test]
fn a_seat_kept_for_a_file_is_free_once_its_attempt_ended() {
    let mut desk = Desk::knowing(1);
    let (gone, next) = (DownloadId::new(), DownloadId::new());
    assert!(desk.book.admit(gone, 5, desk.now).is_some());
    assert!(!desk.book.admit(next, 5, desk.now).is_some());
    desk.book.attempt_ended(gone, 1);
    assert!(desk.book.admit(next, 5, desk.now).is_some());
}

#[test]
fn only_as_many_files_wish_for_a_seat_as_may_run() {
    let mut desk = Desk::knowing(2);
    desk.wait(DownloadId::new(), 10);
    desk.serve(2);
    for _ in 0..5 {
        assert!(!desk.book.admit(DownloadId::new(), 1, desk.now).is_some());
    }
    assert_eq!(desk.book.wishes(desk.now), 1);
    desk.pass(Duration::from_secs(5));
    assert_eq!(desk.book.wishes(desk.now), 0, "not repeated, not kept");
}

#[test]
fn one_more_is_tried_after_a_quiet_time_and_costs_one_refusal() {
    let mut desk = Desk::new();
    desk.wait(DownloadId::new(), 20);
    desk.wait(DownloadId::new(), 1);
    desk.serve(6);
    desk.pass(RAISE - Duration::from_secs(1));
    assert_eq!(desk.serve(6), 0);
    desk.pass(Duration::from_secs(2));
    assert_eq!(desk.serve(6), 1, "one request");
    assert_eq!(desk.book.limit.map(|limit| limit.value), Some(6));
    desk.pass(RAISE);
    assert_eq!(desk.serve(6), 0, "the next try comes later");
    desk.pass(RAISE + Duration::from_secs(1));
    // The hoster allows more by now.
    for more in 7..=9 {
        assert_eq!(desk.serve(9), 0);
        assert_eq!(desk.book.limit.map(|limit| limit.value), Some(more));
        desk.pass(Duration::from_secs(5));
    }
    assert_eq!(desk.serve(9), 1, "and then one refusal again");
}

#[test]
fn a_limit_learned_in_a_disturbance_is_soon_corrected() {
    let mut desk = Desk::new();
    desk.wait(DownloadId::new(), 20);
    desk.wait(DownloadId::new(), 20);
    desk.serve(10);
    let (left, runs) = {
        let mut files = desk.book.open.keys().copied();
        (files.next().expect("file"), files.next().expect("file"))
    };
    desk.pass(COOLDOWN + RECENTLY);
    // Seven connections end, and the hoster refuses everybody for a moment.
    for _ in 0..desk.open(left) {
        desk.book.closed(left, desk.now);
    }
    desk.book.closed(runs, desk.now);
    desk.pass(RECENTLY);
    assert!(desk.serve(0) >= 1);
    let low = desk.book.limit.expect("limit").value;
    assert!(low < 10);
    desk.pass(RAISE + Duration::from_secs(1));
    assert!(desk.serve(10) <= 3, "a few, to know that ten is right");
    assert_eq!(desk.book.open_total(), 10, "back at what ran before");
}

#[test]
fn an_ended_connection_the_hoster_still_counts_keeps_its_seat() {
    let mut desk = Desk::knowing(4);
    desk.wait(DownloadId::new(), 1);
    let file = DownloadId::new();
    desk.wait(file, 10);
    desk.serve(4);
    desk.end(file);
    // Still counted: the hoster refuses, though three run. The others are not held up by it.
    assert_eq!(desk.serve(3), 1);
    assert_eq!(desk.book.limit.map(|limit| limit.value), Some(4));
    assert_eq!(desk.book.settle_time(), Duration::from_secs(1));
    assert_eq!(desk.book.cooling(desk.now), None);
    desk.pass(Duration::from_secs(1));
    assert_eq!(desk.serve(3), 1, "refused again: now everybody waits");
    assert_eq!(desk.book.cooling(desk.now), Some(COOLDOWN));
    desk.pass(COOLDOWN);
    assert_eq!(desk.serve(4), 0);
    assert_eq!(desk.book.open_total(), 4);
    assert_eq!(desk.book.settle_time(), Duration::from_secs(2));
    desk.pass(Duration::from_secs(200));
    desk.pass(Duration::from_secs(200));
    assert_eq!(desk.book.settle_time(), SETTLE_LEAST, "and shorter again");
}

#[test]
fn a_hoster_that_limits_the_connections_of_a_file_is_told_apart() {
    let mut desk = Desk::new();
    let (one, two) = (DownloadId::new(), DownloadId::new());
    desk.wait(one, 10);
    while let (tickets, _) = desk.ask()
        && !tickets.is_empty()
    {
        desk.now += Duration::from_millis(1);
        for ticket in tickets {
            if desk.open(one) < 4 {
                desk.book.accepted(ticket, desk.now);
            } else {
                desk.book.refused(ticket, desk.now);
            }
        }
    }
    assert_eq!(desk.book.limit.map(|limit| limit.confirmed), Some(false));
    desk.pass(COOLDOWN);
    assert!(
        desk.book.admit(two, 5, desk.now).is_some(),
        "another file may try"
    );
    desk.wait(two, 1);
    desk.serve(usize::MAX);
    assert_eq!(desk.open(two), 1);
    assert_eq!((desk.book.limit, desk.book.per_file), (None, Some(4)));
}

#[test]
fn an_idle_account_is_forgotten_after_an_hour() {
    let mut desk = Desk::new();
    let file = DownloadId::new();
    desk.wait(file, 20);
    desk.serve(5);
    desk.pass(REMEMBERED);
    assert!(desk.book.limit.is_some(), "it runs");
    desk.book.waiters.clear();
    for _ in 0..5 {
        desk.book.closed(file, desk.now);
    }
    desk.pass(Duration::from_secs(1));
    assert_eq!(desk.book.limit, None);
    assert!(desk.book.refusals > 0, "counted since the start");
}

#[test]
fn a_file_that_runs_is_no_file_that_starts() {
    let mut desk = Desk::knowing(4);
    let (runs, next) = (DownloadId::new(), DownloadId::new());
    assert!(desk.book.admit(runs, 5, desk.now).is_some());
    desk.wait(runs, 1);
    desk.serve(4);
    desk.pass(RECENTLY);
    refuse_start(&mut desk, DownloadId::new());
    desk.pass(SETTLE_LEAST);
    assert!(desk.book.admit(next, 5, desk.now).is_some());
}

#[test]
fn the_end_of_an_earlier_attempt_leaves_the_next_one_alone() {
    let mut desk = Desk::knowing(4);
    let file = DownloadId::new();
    let first = desk.book.admit(file, 5, desk.now).expect("free");
    let second = desk.book.admit(file, 5, desk.now).expect("free");
    desk.book.attempt_ended(file, first);
    assert_eq!(desk.book.taken(desk.now), 1);
    desk.book.attempt_ended(file, second);
    assert_eq!(desk.book.taken(desk.now), 0);
}

#[test]
fn a_number_learned_for_each_file_too_low_rises() {
    let mut desk = Desk::new();
    let file = DownloadId::new();
    desk.book.per_file = Some(2);
    desk.book.raise_at = Some(desk.now + RAISE);
    desk.wait(file, 10);
    desk.serve(8);
    assert_eq!(desk.open(file), 2);
    desk.pass(RAISE);
    for more in 3..=8 {
        assert_eq!(desk.serve(8), 0);
        assert_eq!(desk.open(file), more);
        desk.pass(Duration::from_secs(5));
    }
    assert_eq!(desk.serve(8), 1);
    assert_eq!((desk.book.limit, desk.book.per_file), (None, Some(8)));
    assert_eq!(desk.serve(8), 0, "and not again at once");
}

#[test]
fn a_refusal_before_the_files_first_answer_says_nothing_of_the_file() {
    let mut desk = Desk::new();
    let (runs, starts) = (DownloadId::new(), DownloadId::new());
    desk.wait(runs, 3);
    desk.serve(3);
    desk.wait(starts, 2);
    let (tickets, _) = desk.ask();
    desk.now += Duration::from_millis(1);
    desk.book.refused(tickets[1], desk.now);
    assert_eq!(desk.book.last_further, None);
}

#[test]
fn files_of_one_connection_find_a_higher_limit_after_an_hour() {
    let mut desk = Desk::new();
    let files: Vec<_> = (0..5).map(|_| DownloadId::new()).collect();
    for file in &files[..2] {
        assert!(desk.book.admit(*file, 5, desk.now).is_some());
        desk.wait(*file, 1);
        desk.serve(2);
    }
    assert!(desk.book.admit(files[2], 5, desk.now).is_some());
    desk.wait(files[2], 1);
    assert_eq!(desk.serve(2), 1);
    let attempts = desk.book.attempts;
    desk.book.attempt_ended(files[2], attempts);
    desk.book.waiters.clear();
    desk.book.doubt = None;
    desk.book.limit = Some(Limit {
        value: 2,
        confirmed: true,
    });
    desk.pass(REMEMBERED / 2);
    assert!(desk.book.admit(files[2], 5, desk.now).is_none());
    desk.pass(REMEMBERED / 2);
    for file in &files[2..] {
        assert!(desk.book.admit(*file, 5, desk.now).is_some());
        desk.wait(*file, 1);
        assert_eq!(desk.serve(5), 0);
        desk.pass(Duration::from_secs(5));
    }
    assert_eq!(desk.book.limit.map(|limit| limit.value), Some(5));
}

#[test]
fn only_a_file_without_a_connection_counts_as_refused() {
    let mut desk = Desk::new();
    let file = DownloadId::new();
    desk.wait(file, 5);
    assert!(desk.serve(3) > 0);
    desk.pass(Duration::from_secs(20 * 60));
    assert_eq!(desk.book.refused_for(file, desk.now), Duration::ZERO);
}

#[test]
fn a_limit_learned_while_others_start_is_looked_into_at_once() {
    let mut desk = Desk::new();
    let files: Vec<_> = (0..5).map(|_| DownloadId::new()).collect();
    for file in &files {
        desk.book.admit(*file, 5, desk.now).expect("starts");
    }
    // The links of three are looked at, which takes three of the six connections.
    desk.wait(files[0], 6);
    desk.serve(3);
    assert_eq!(desk.book.limit.map(|limit| limit.value), Some(3));
    for _ in &files[1..] {
        desk.book.looked_at(desk.now);
    }
    for file in &files[1..] {
        desk.wait(*file, 1);
    }
    let mut refused = 0;
    for _ in 0..8 {
        desk.pass(SETTLE_LEAST);
        refused += desk.serve(6);
    }
    assert_eq!(desk.book.open_total(), 6, "{:?}", desk.book.limit);
    assert!(refused <= 3, "{refused}");
}

#[path = "book_tests/doubt.rs"]
mod doubt;

#[path = "book_tests/orders.rs"]
mod orders;
