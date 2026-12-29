//! A check without an answer is asked again before anything is recorded, and a link that stays
//! without one is not started by itself (RD-1740-07).

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

#[tokio::test]
async fn an_account_silent_twice_answers_the_third_time_and_the_hand_over_goes_on() {
    let multihoster = StandIn::multihoster("testdebrid", 91, Answer::SilentFor(2));
    let setup = setup(&[&multihoster], None).await;

    hand_over(&setup.harness, true).await;

    let router = &setup.harness.router;
    let row = common::eventually(common::WAIT, "the link was never queued", || async move {
        let (_, rows) = common::get_json(router, "/api/v1/downloads").await;
        rows.as_array()?.first().cloned()
    })
    .await;
    assert_eq!(row["source"], LINK, "{row}");
    assert_eq!(multihoster.checks(), 3);
}

#[tokio::test]
async fn an_account_that_stays_silent_is_asked_three_times_and_nothing_starts() {
    let multihoster = StandIn::multihoster("testdebrid", 92, Answer::SilentFor(usize::MAX));
    let setup = setup(&[&multihoster], None).await;
    let mut completed = setup.harness.link_check.follow_completed();

    hand_over(&setup.harness, true).await;

    completed.recv().await.expect("the check ends");
    let found = setup
        .harness
        .database
        .list_candidates()
        .await
        .expect("candidates");
    assert_eq!(found[0].state, LinkCandidateState::Error, "{found:?}");
    assert_eq!(found[0].error_code.as_deref(), Some("plugin.http_timeout"));
    assert_eq!(multihoster.checks(), 3);
    let (_, rows) = common::get_json(&setup.harness.router, "/api/v1/downloads").await;
    assert_eq!(rows, json!([]), "a link nobody confirmed starts nothing");
}

/// A server that answers every request with `status`, and closes each connection without a word
/// for as long as `silent` says.
async fn server(status: u16, silent: usize) -> (std::net::SocketAddr, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = listener.local_addr().expect("address");
    let connections = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&connections);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let number = counted.fetch_add(1, Ordering::SeqCst) + 1;
            let mut request = vec![0_u8; 4096];
            let _ = socket.read(&mut request).await;
            if number > silent {
                let answer = format!(
                    "HTTP/1.1 {status} Answer\r\nContent-Type: application/octet-stream\r\n\
                     Content-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(answer.as_bytes()).await;
            }
        }
    });
    (address, connections)
}

/// The recorded check of a direct link at `address`.
async fn direct(address: std::net::SocketAddr) -> rd_core::LinkCandidate {
    let setup = setup(&[], None).await;
    hand_over_link(&setup.harness, &format!("http://{address}/file.bin"), false).await;
    let database = &setup.harness.database;
    common::eventually(common::WAIT, "the link was never checked", || async move {
        database
            .list_candidates()
            .await
            .expect("candidates")
            .into_iter()
            .find(|link| link.checked_at.is_some() && link.state != LinkCandidateState::Checking)
    })
    .await
}

/// A try is a `HEAD` and, when that got nothing, a `GET`.
#[tokio::test]
async fn a_direct_link_is_asked_again_when_its_server_said_nothing() {
    let (address, _) = server(200, 4).await;
    let found = direct(address).await;
    assert_eq!(found.state, LinkCandidateState::Online, "{found:?}");

    let (address, connections) = server(200, usize::MAX).await;
    let found = direct(address).await;
    assert_eq!(
        found.error_code.as_deref(),
        Some("collector.check_inconclusive"),
        "{found:?}"
    );
    assert_eq!(connections.load(Ordering::SeqCst), 6);
}

#[tokio::test]
async fn a_direct_link_whose_server_answered_is_asked_once() {
    let (address, connections) = server(503, 0).await;
    let found = direct(address).await;
    assert_eq!(
        found.error_code.as_deref(),
        Some("collector.check_inconclusive"),
        "{found:?}"
    );
    assert_eq!(connections.load(Ordering::SeqCst), 2);
}
