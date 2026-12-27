//! Hundreds of random orders of answers: a hoster with six connections, one large file and five
//! small ones that start together, and what the look at a link takes counts as a connection.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use rd_core::DownloadId;

use crate::account_gate::book::Book;

/// Random numbers from a seed.
struct Dice(u64);

impl Dice {
    fn below(&mut self, most: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % most
    }
}

enum Event {
    ProbeArrives(usize, u64),
    ProbeAnswered(usize, u64, bool),
    Arrives(u64),
    Answered(u64, bool),
    Ends(usize),
    Start(usize),
}

struct File {
    id: DownloadId,
    left: i64,
    attempt: u64,
    running: bool,
    waiting: Vec<u64>,
}

/// Answers the limit in the end and for how many milliseconds the large file ran alone with too
/// few connections; an answer takes up to twice `slow` milliseconds.
fn run(seed: u64, slow: u64) -> (Option<usize>, u64) {
    let begun = Instant::now();
    let mut dice = Dice(seed * 7919 + 1);
    let mut book = Book::default();
    let mut files: Vec<File> = (0..6)
        .map(|n| File {
            id: DownloadId::new(),
            left: if n == 0 { 80 } else { 8 },
            attempt: 0,
            running: false,
            waiting: Vec::new(),
        })
        .collect();
    let mut events: Vec<(u64, Event)> = (0..6)
        .map(|n| (dice.below(slow), Event::Start(n)))
        .collect();
    let mut owner: HashMap<u64, usize> = HashMap::new();
    let (mut server, mut tickets) = (0_usize, 0_u64);
    let mut alone_low = 0;
    for ms in 0..60_000_u64 {
        if ms % 50 != 0 && !events.iter().any(|(at, _)| *at <= ms) {
            continue;
        }
        let now = begun + Duration::from_millis(ms);
        book.tidy(now);
        let mut due = Vec::new();
        let mut i = 0;
        while i < events.len() {
            if events[i].0 <= ms {
                due.push(events.swap_remove(i).1);
            } else {
                i += 1;
            }
        }
        for event in due {
            match event {
                Event::Start(n) => {
                    if files[n].left <= 0 {
                        continue;
                    }
                    if let Some(attempt) = book.admit(files[n].id, 5, now) {
                        files[n].attempt = attempt;
                        events.push((ms + 1 + dice.below(slow), Event::ProbeArrives(n, attempt)));
                    } else {
                        events.push((ms + 250 + dice.below(slow), Event::Start(n)));
                    }
                }
                Event::ProbeArrives(n, a) => {
                    let ok = server < 6;
                    if ok {
                        server += 1;
                    }
                    events.push((ms + 1 + dice.below(slow), Event::ProbeAnswered(n, a, ok)));
                }
                Event::ProbeAnswered(n, a, ok) => {
                    if ok {
                        server -= 1;
                        book.looked_at(now);
                        files[n].running = true;
                        for _ in 0..6.min(files[n].left) {
                            tickets += 1;
                            owner.insert(tickets, n);
                            files[n].waiting.push(tickets);
                            book.wait(tickets, files[n].id, now);
                        }
                    } else {
                        book.start_refused(files[n].id, now);
                        book.attempt_ended(files[n].id, a);
                        events.push((ms + 2000 + dice.below(slow), Event::Start(n)));
                    }
                }
                Event::Arrives(t) => {
                    let ok = server < 6;
                    if ok {
                        server += 1;
                    }
                    events.push((ms + 1 + dice.below(slow), Event::Answered(t, ok)));
                }
                Event::Answered(t, ok) => {
                    let n = owner[&t];
                    if ok {
                        book.accepted(t, now);
                        files[n].left -= 1;
                        events.push((ms + 1000 + dice.below(slow), Event::Ends(n)));
                    } else {
                        book.refused(t, now);
                        tickets += 1;
                        owner.insert(tickets, n);
                        book.wait(tickets, files[n].id, now);
                        files[n].waiting.push(tickets);
                    }
                }
                Event::Ends(n) => {
                    server -= 1;
                    book.closed(files[n].id, now);
                    if files[n].left > 0 {
                        tickets += 1;
                        owner.insert(tickets, n);
                        files[n].waiting.push(tickets);
                        book.wait(tickets, files[n].id, now);
                    } else {
                        for t in files[n].waiting.drain(..) {
                            book.stop_waiting(t);
                        }
                        if !book.has_connections(files[n].id) {
                            book.attempt_ended(files[n].id, files[n].attempt);
                            files[n].running = false;
                        }
                    }
                }
            }
        }
        while let Some((t, beyond)) = book.next(now) {
            book.ask(t, beyond, now);
            events.push((ms + 1 + dice.below(slow), Event::Arrives(t)));
        }
        if ms % 50 == 0
            && files[1..].iter().all(|f| f.left <= 0)
            && files[0].left > 0
            && book.open_total() < 5
            && (book.limit.is_some_and(|l| l.value < 5) || book.per_file.is_some_and(|l| l < 5))
        {
            alone_low += 50;
        }
        if files
            .iter()
            .all(|f| f.left <= 0 && !book.has_connections(f.id))
        {
            return (book.limit.map(|l| l.value), alone_low);
        }
    }
    (book.limit.map(|l| l.value), alone_low)
}

#[test]
fn the_limit_is_found_in_whatever_order_the_answers_come() {
    for slow in [4, 20, 60] {
        for seed in 1..=100 {
            let (limit, low) = run(seed, slow);
            assert!(
                low <= 2000 && limit.is_none_or(|limit| limit == 6),
                "seed {seed}, {slow} ms: {limit:?}, too few for {low} ms"
            );
        }
    }
}
