//! What a server may do to an open connection: open channels of its own, exchange new keys, and
//! send more than one receive window holds.

use std::time::{Duration, Instant};

use rd_scheduler::RunOutcome;

use crate::{
    fixture_server::{Fixture, RemoteFile},
    support::{Harness, host_key, payload},
};

/// Several times the 2 MiB a channel may receive before the client has to ask for more.
fn long_payload() -> Vec<u8> {
    (0..24 * 1024 * 1024u32)
        .map(|index| (index % 251) as u8)
        .collect()
}

async fn fetch(harness: &Harness, content: &[u8]) {
    harness.allow_first_use_trust().await;
    harness
        .fixture
        .put("/srv/movie.bin", RemoteFile::new(content));
    let file = harness.queue("/srv/movie.bin", "movie.bin").await;
    let outcome = harness.run(&file).await;
    let RunOutcome::Fetched { part_path } = &outcome else {
        panic!("{outcome:?}");
    };
    let written = tokio::fs::read(part_path).await.expect("part file");
    assert!(written == content, "{} bytes arrived", written.len());
}

/// Each one accepted would hold memory here until the connection ends.
#[tokio::test(flavor = "multi_thread")]
async fn a_channel_the_server_opens_is_refused_and_the_transfer_goes_on() {
    let harness = Harness::start().await;
    let connection = harness.fixture.connection.clone();
    let opens = async {
        let server = loop {
            let open = connection.lock().expect("connection").clone();
            match open {
                Some(server) => break server,
                None => tokio::time::sleep(Duration::from_millis(1)).await,
            }
        };
        for number in 0..20 {
            let opened = server.channel_open_forwarded_tcpip("localhost", 1, "localhost", 2);
            let refused = matches!(opened.await, Err(russh::Error::ChannelOpenFailure(_)));
            assert!(refused, "channel {number} was not refused");
        }
    };
    let content = long_payload();
    tokio::join!(fetch(&harness, &content), opens);
}

/// The receive window grows as the client reads; a file far beyond it arrives whole.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_larger_than_the_receive_window_arrives_whole() {
    let harness = Harness::start().await;
    let content = long_payload();
    let started = Instant::now();
    fetch(&harness, &content).await;
    println!("{} bytes in {:?}", content.len(), started.elapsed());
}

/// The server asks for new keys again and again; its unchanged host key passes each time.
#[tokio::test(flavor = "multi_thread")]
async fn new_keys_within_a_transfer_do_not_interrupt_it() {
    let limits = russh::Limits::new(32 * 1024, 1 << 30, Duration::from_secs(3600));
    let kex = russh::Preferred::default().kex;
    let fixture = Fixture::start_limited(vec![host_key()], None, kex, limits).await;
    let harness = Harness::start_with(fixture).await;
    fetch(&harness, &payload()).await;
}
