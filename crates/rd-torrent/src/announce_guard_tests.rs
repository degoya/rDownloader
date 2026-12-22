//! The announce itself, made by the engine's own tracker client against servers on loopback.
//! Each case has its other half: the same announce arrives once the rule allows it.

use std::{
    collections::HashSet,
    net::Ipv4Addr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use futures_util::StreamExt as _;
use librqbit::dht::Id20;
use librqbit_tracker_comms::{AnnounceGuard, TrackerComms, UdpTrackerClient, set_announce_guard};
use rd_http::AddressPolicy;
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream, UdpSocket},
};
use tokio_util::sync::CancellationToken;

use super::guard;
use crate::session::SessionConfig;

/// Long enough for many announces on loopback, short of the engine's first retry.
const WAIT: Duration = Duration::from_secs(2);

/// An answer naming one peer, 127.0.0.1:4660.
const ONE_PEER: &[u8] = b"d8:intervali1800e5:peers6:\x7f\x00\x00\x01\x12\x34e";

fn rules(policy: Option<AddressPolicy>) -> AnnounceGuard {
    guard(&SessionConfig::default(), "rDownloader test", policy).expect("guard")
}

/// Whether an announce to `url` under `rules` brought a peer.
async fn finds_a_peer(rules: AnnounceGuard, url: &str) -> bool {
    set_announce_guard(rules);
    let client = UdpTrackerClient::new(CancellationToken::new(), None)
        .await
        .expect("UDP client");
    let mut peers = TrackerComms::start(
        Id20::new([1; 20]),
        Id20::new([2; 20]),
        HashSet::from([url.parse().expect("URL")]),
        Box::new(()),
        None,
        6881,
        reqwest::Client::new(),
        client,
    )
    .expect("a tracker");
    matches!(tokio::time::timeout(WAIT, peers.next()).await, Ok(Some(_)))
}

/// Reads one request's head.
async fn request(stream: &mut TcpStream) {
    let mut raw = Vec::new();
    let mut buffer = [0_u8; 1024];
    while !raw.windows(4).any(|window| window == b"\r\n\r\n") {
        match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(read) => raw.extend_from_slice(&buffer[..read]),
        }
    }
}

fn answer(head: &str, body: &[u8]) -> Vec<u8> {
    let mut response = format!(
        "HTTP/1.1 {head}content-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    response.extend_from_slice(body);
    response
}

/// A server that gives every request `response`; its port, and the requests it saw.
async fn server(response: Vec<u8>) -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("bind");
    let port = listener.local_addr().expect("address").port();
    let requests = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&requests);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            request(&mut stream).await;
            seen.fetch_add(1, Ordering::SeqCst);
            let _ = stream.write_all(&response).await;
            let _ = stream.shutdown().await;
        }
    });
    (port, requests)
}

async fn tracker() -> (u16, Arc<AtomicUsize>) {
    server(answer("200 OK\r\n", ONE_PEER)).await
}

async fn redirecting_to(target: &str) -> u16 {
    let head = format!("302 Found\r\nlocation: {target}\r\n");
    server(answer(&head, b"")).await.0
}

#[tokio::test]
async fn an_address_on_this_machine_is_asked_only_when_allowed() {
    let (port, requests) = tracker().await;
    for host in ["127.0.0.1", "localhost"] {
        let url = format!("http://{host}:{port}/announce");
        assert!(!finds_a_peer(rules(Some(AddressPolicy::new(false))), &url).await);
        assert_eq!(requests.load(Ordering::SeqCst), 0, "{host} was asked");
        assert!(finds_a_peer(rules(None), &url).await, "{host}");
        assert_eq!(requests.swap(0, Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn a_redirect_is_judged_like_the_tracker_itself() {
    let (port, requests) = tracker().await;
    // Loopback stands in for the public tracker; the target is a name of the own network.
    let public = || AddressPolicy::new(false).with_loopback();
    let inward = redirecting_to(&format!("http://localhost:{port}/announce")).await;
    let url = format!("http://127.0.0.1:{inward}/announce");
    assert!(!finds_a_peer(rules(Some(public())), &url).await);
    // The same for an address the policy refuses a redirect to.
    let literal = redirecting_to(&format!("http://127.0.0.1:{port}/announce")).await;
    let url = format!("http://127.0.0.1:{literal}/announce");
    let refusing = public().refusing_redirects_to(&[port]);
    assert!(!finds_a_peer(rules(Some(refusing)), &url).await);
    assert_eq!(
        requests.load(Ordering::SeqCst),
        0,
        "a redirect was followed"
    );

    assert!(finds_a_peer(rules(Some(public())), &url).await);
}

#[tokio::test]
async fn a_udp_tracker_on_this_machine_is_asked_only_when_allowed() {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("bind");
    let port = socket.local_addr().expect("address").port();
    let mut packet = [0_u8; 64];
    for host in ["127.0.0.1", "localhost"] {
        let url = format!("udp://{host}:{port}/announce");
        finds_a_peer(rules(Some(AddressPolicy::new(false))), &url).await;
        assert!(socket.try_recv(&mut packet).is_err(), "{host} was asked");
        finds_a_peer(rules(None), &url).await;
        assert!(socket.try_recv(&mut packet).is_ok(), "{host}");
        while socket.try_recv(&mut packet).is_ok() {}
    }
}

/// Serves one request with a body that never ends and answers how much of it was taken before
/// the other side closed.
async fn endless(listener: TcpListener) -> usize {
    let (mut stream, _) = listener.accept().await.expect("accept");
    request(&mut stream).await;
    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await;
    let chunk = [b'0'; 16 * 1024];
    let mut taken = 0;
    while stream.write_all(&chunk).await.is_ok() {
        taken += chunk.len();
    }
    taken
}

#[tokio::test]
async fn an_answer_without_an_end_is_cut_off() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("bind");
    let port = listener.local_addr().expect("address").port();
    let served = tokio::spawn(endless(listener));
    let found = finds_a_peer(rules(None), &format!("http://127.0.0.1:{port}/announce")).await;
    assert!(!found);
    let taken = tokio::time::timeout(Duration::from_secs(5), served)
        .await
        .expect("the answer is still being read")
        .expect("server");
    // What the sockets of both sides hold comes on top of the limit.
    assert!(taken < 32 * 1024 * 1024, "{taken} bytes were taken");
}

#[tokio::test]
async fn a_tracker_that_never_answers_is_given_up() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("bind");
    let port = listener.local_addr().expect("address").port();
    let closed = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        request(&mut stream).await;
        // Nothing is said; the other side has to be the one that ends it.
        let mut rest = [0_u8; 16];
        !matches!(stream.read(&mut rest).await, Ok(read) if read > 0)
    });
    let mut rules = rules(None);
    assert!(rules.timeout <= Duration::from_secs(60));
    rules.timeout = Duration::from_millis(300);
    assert!(!finds_a_peer(rules, &format!("http://127.0.0.1:{port}/announce")).await);
    assert!(
        tokio::time::timeout(Duration::from_secs(1), closed)
            .await
            .expect("the connection is still open")
            .expect("server")
    );
}
