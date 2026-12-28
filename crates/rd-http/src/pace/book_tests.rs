//! What the book makes of several connections: which of them it judges together, and whom it asks.

use std::{net::SocketAddr, sync::Arc, time::Duration};

use rd_core::DownloadId;
use rd_limits::{LimiterRegistry, TransferScope};

use super::{
    Answered, Meter, PaceBook, PaceEventKind, PaceHoster, PaceRules, SlowReason, StreamPace,
    WaitsFor,
};

const FAST: usize = 40_000;

/// A look every 20 ms, and rules to match.
const LOOK: Duration = Duration::from_millis(20);

fn book() -> PaceBook {
    let book = PaceBook::with_rules(PaceRules {
        slow_for: Duration::from_millis(400),
        held_over: Duration::from_millis(100),
        per_file: Duration::ZERO,
        ..PaceRules::default()
    });
    book.set_replaces(true);
    book
}

/// One request of a new file of `hoster`, over the connection from `port`.
fn request(book: &PaceBook, hoster: &str, port: u16, version: http::Version) -> Request {
    let hoster = PaceHoster {
        key: hoster.to_owned(),
        name: hoster.to_owned(),
    };
    let id = DownloadId::new();
    let here = SocketAddr::from(([127, 0, 0, 1], port));
    let there = SocketAddr::from(([127, 0, 0, 1], 443));
    let answered = Answered {
        version,
        addresses: Some((here, there)),
        replaceable: true,
    };
    let limiter = LimiterRegistry::new().scoped(TransferScope::default());
    let pace = book.file(id, hoster).stream(answered, &limiter);
    Request {
        id,
        meter: pace.shared_meter(),
        pace,
    }
}

struct Request {
    id: DownloadId,
    pace: StreamPace,
    meter: Arc<Meter>,
}

/// Lets every request receive so many bytes between two looks, for `looks` looks.
async fn run(book: &PaceBook, requests: &[(&Request, usize)], looks: u32) {
    let _waits: Vec<_> = requests
        .iter()
        .map(|(request, _)| request.meter.waits(WaitsFor::Hoster))
        .collect();
    for _ in 0..looks {
        tokio::time::sleep(LOOK).await;
        for (request, bytes) in requests {
            request.meter.received(*bytes);
        }
        book.tick(0.0);
    }
}

fn replaced(book: &PaceBook) -> usize {
    let events = book.report().events;
    let replaced = |row: &&super::PaceEvent| row.event == PaceEventKind::ConnectionReplaced;
    events.iter().filter(replaced).count()
}

/// Another hoster's server is nearer and takes the line: that is no doing of the first.
#[tokio::test]
async fn a_stronger_hoster_beside_it_makes_none_slow() {
    let book = book();
    let weak = request(&book, "weak", 1, http::Version::HTTP_11);
    book.tick(0.0);
    run(&book, &[(&weak, FAST)], 15).await;
    let strong = request(&book, "strong", 2, http::Version::HTTP_11);
    run(&book, &[(&weak, FAST / 20), (&strong, FAST)], 40).await;
    assert_eq!(book.reasons().get(&weak.id), None);
    assert_eq!(replaced(&book), 0);

    // Beside one of its own that stays fast it is the hoster's doing.
    let same = request(&book, "weak", 3, http::Version::HTTP_11);
    run(&book, &[(&weak, FAST / 40), (&same, FAST)], 40).await;
    assert_eq!(book.reasons().get(&weak.id), Some(&SlowReason::Hoster));
}

/// Over HTTP/2 the files of one connection leave it together, as one replacement.
#[tokio::test]
async fn every_request_of_one_connection_is_asked_once() {
    let book = book();
    let one = request(&book, "hoster", 1, http::Version::HTTP_2);
    let other = request(&book, "hoster", 1, http::Version::HTTP_2);
    book.tick(0.0);
    run(&book, &[(&one, FAST), (&other, FAST)], 15).await;
    run(&book, &[(&one, FAST / 40), (&other, FAST / 40)], 40).await;
    let report = book.report();
    assert_eq!(report.connections.len(), 1, "{report:?}");
    assert_eq!(replaced(&book), 2, "noted for both files: {report:?}");

    for request in [&one, &other] {
        let asked = tokio::time::timeout(Duration::from_secs(1), request.meter.asked()).await;
        asked.expect("asked to leave");
    }
    let (first, second) = (one.pace.replacement(), other.pace.replacement());
    let (first, second) = (first.expect("first"), second.expect("second"));
    assert_eq!(first.began, second.began, "one replacement");

    // The first is turned away for both; the second learns of it by its turn.
    *first.turn().await = 2;
    assert_eq!(*second.turn().await, 2);
    first.refused();
    second.refused();
    assert_eq!(book.left_alone().len(), 1);
    assert!(book.take_refused() && !book.take_refused());

    // Nothing is under way any more: a request asked too late goes on where it is.
    assert!(one.pace.replacement().is_none());
    let asked = tokio::time::timeout(Duration::from_millis(50), one.meter.asked()).await;
    assert!(asked.is_err(), "still asked");
}
