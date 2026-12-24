//! A connection that breaks while a body arrives (RD-1650-18): what arrived is synced and
//! recorded before the error goes on, and the next attempt, or the next source, asks for the rest.

use std::{
    collections::HashMap,
    net::SocketAddr,
    path::Path,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use rd_core::{ChunkId, FailureKind};
use rd_limits::ScopedLimiter;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_util::sync::CancellationToken;

use super::{CheckpointSink, DownloadEngine, DownloadOutcome, DownloadRequest, HttpDownloadError};
use crate::{ChunkSpec, MultiSourceRequest, SourceEndpoint, SourceLedger};

const MIB: usize = 1024 * 1024;

/// How a server's answers end.
#[derive(Clone, Copy)]
enum Ends {
    /// The length is announced and the connection closes before it.
    Broken,
    /// No length is announced, so the body ends short without a transport error.
    Short,
}

/// A server of `payload` that closes every connection after `per_connection` bytes of the body.
/// Written on the socket: whatever it sent has left before the connection ends.
struct Server {
    address: SocketAddr,
    /// The start of every range asked for; `None` for a request without one.
    starts: Arc<Mutex<Vec<Option<usize>>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Server {
    async fn start(payload: Vec<u8>, per_connection: usize, ends: Ends, ranges: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("address");
        let starts = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&starts);
        let task = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let start = requested_start(&mut socket).await;
                seen.lock().expect("starts").push(start);
                let start = start.filter(|_| ranges);
                let rest = &payload[start.unwrap_or(0)..];
                let mut head = match start {
                    Some(start) => format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{}\r\n",
                        payload.len() - 1,
                        payload.len()
                    ),
                    None => "HTTP/1.1 200 OK\r\n".to_owned(),
                };
                head.push_str("Content-Type: application/octet-stream\r\nConnection: close\r\n");
                if matches!(ends, Ends::Broken) {
                    head.push_str(&format!("Content-Length: {}\r\n", rest.len()));
                }
                head.push_str("\r\n");
                // A client that hung up is no concern of the server's.
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket
                    .write_all(&rest[..rest.len().min(per_connection)])
                    .await;
                let _ = socket.shutdown().await;
            }
        });
        Self {
            address,
            starts,
            task,
        }
    }

    fn starts(&self) -> Vec<Option<usize>> {
        self.starts.lock().expect("starts").clone()
    }

    fn url(&self) -> url::Url {
        format!("http://{}/file", self.address)
            .parse()
            .expect("fixture URL")
    }
}

/// Reads one request's head and answers the first byte its `Range` names.
async fn requested_start(socket: &mut TcpStream) -> Option<usize> {
    let mut head = Vec::new();
    let mut buffer = [0_u8; 1024];
    while !head.windows(4).any(|end| end == b"\r\n\r\n") {
        match socket.read(&mut buffer).await {
            Ok(read) if read > 0 => head.extend_from_slice(&buffer[..read]),
            _ => return None,
        }
    }
    let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
    head.lines()
        .find_map(|line| line.strip_prefix("range: bytes="))
        .and_then(|range| range.split('-').next()?.parse().ok())
}

/// Remembers the offsets confirmed for each chunk.
#[derive(Default)]
struct Ledger {
    committed: Mutex<HashMap<ChunkId, u64>>,
}

impl Ledger {
    fn committed(&self, chunk: ChunkId) -> Option<u64> {
        self.committed.lock().expect("ledger").get(&chunk).copied()
    }
}

#[async_trait]
impl CheckpointSink for Ledger {
    async fn commit(&self, chunk_id: ChunkId, committed_offset: u64) -> anyhow::Result<()> {
        self.committed
            .lock()
            .expect("ledger")
            .insert(chunk_id, committed_offset);
        Ok(())
    }
}

#[async_trait]
impl SourceLedger for Ledger {
    async fn source_delivered(&self, _position: u32, _bytes: u64) -> anyhow::Result<()> {
        Ok(())
    }

    async fn source_failed(
        &self,
        _position: u32,
        _code: &str,
        _retry_after_seconds: Option<u64>,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    async fn source_isolated(&self, _position: u32, _code: &str) -> anyhow::Result<()> {
        Ok(())
    }

    async fn chunk_marked(
        &self,
        _chunk_id: ChunkId,
        _position: Option<u32>,
        _verified: bool,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    async fn chunk_rewound(&self, _chunk_id: ChunkId, _committed: u64) -> anyhow::Result<()> {
        Ok(())
    }
}

fn payload(length: usize) -> Vec<u8> {
    rd_testkit::payload(length)
}

/// The whole file as one chunk, confirmed up to `committed`.
fn whole(id: ChunkId, length: usize, committed: u64) -> ChunkSpec {
    ChunkSpec {
        id,
        start: 0,
        end: Some(length as u64),
        committed,
    }
}

fn engine() -> DownloadEngine {
    DownloadEngine::new(reqwest::Client::new(), ScopedLimiter::unlimited())
}

/// One attempt at the whole file from what `ledger` confirmed.
async fn attempt(
    server: &Server,
    part_path: &Path,
    id: ChunkId,
    length: usize,
    ranges: bool,
    ledger: &Arc<Ledger>,
) -> Result<DownloadOutcome, HttpDownloadError> {
    let committed = ledger.committed(id).unwrap_or(0);
    let mut request = DownloadRequest::get(
        server.url(),
        part_path.to_path_buf(),
        Some(length as u64),
        vec![whole(id, length, committed)],
    );
    request.use_ranges = ranges;
    engine()
        .download(
            request,
            Arc::clone(ledger) as Arc<dyn CheckpointSink>,
            CancellationToken::new(),
        )
        .await
}

fn assert_transient(result: Result<DownloadOutcome, HttpDownloadError>, code: &str) {
    match result {
        Err(HttpDownloadError::Failure(failure)) => {
            assert_eq!(failure.code.as_deref(), Some(code), "{failure:?}");
            assert!(
                matches!(failure.category, FailureKind::Transient { .. }),
                "{failure:?}"
            );
        }
        other => panic!("expected {code}, got {other:?}"),
    }
}

/// Every connection breaks after one mebibyte, far below a checkpoint's worth; each attempt asks
/// for the file from the byte after it.
#[tokio::test]
async fn each_attempt_asks_for_the_file_from_where_the_last_one_broke() {
    let length = 2 * MIB + 4321;
    let content = payload(length);
    let server = Server::start(content.clone(), MIB, Ends::Broken, true).await;
    let directory = tempfile::tempdir().expect("temporary directory");
    let part_path = directory.path().join("payload.part");
    let ledger = Arc::new(Ledger::default());
    let id = ChunkId::new();
    for broken in 1..=2_u64 {
        let result = attempt(&server, &part_path, id, length, true, &ledger).await;
        assert_transient(result, "download.network_failed");
        assert_eq!(ledger.committed(id), Some(broken * MIB as u64));
    }
    let outcome = attempt(&server, &part_path, id, length, true, &ledger)
        .await
        .expect("the rest fits one connection");
    assert_eq!(outcome, DownloadOutcome::Complete);
    assert_eq!(server.starts(), [Some(0), Some(MIB), Some(2 * MIB)]);
    let written = tokio::fs::read(&part_path).await.expect("part");
    assert!(written == content, "{} bytes arrived", written.len());
}

/// A body that ends short without an error of the connection keeps what it brought.
#[tokio::test]
async fn a_body_that_ends_short_is_recorded_up_to_its_end() {
    let length = 2 * MIB;
    let server = Server::start(payload(length), MIB, Ends::Short, true).await;
    let directory = tempfile::tempdir().expect("temporary directory");
    let part_path = directory.path().join("payload.part");
    let ledger = Arc::new(Ledger::default());
    let id = ChunkId::new();
    let result = attempt(&server, &part_path, id, length, true, &ledger).await;
    assert_transient(result, "download.response_truncated");
    assert_eq!(ledger.committed(id), Some(MIB as u64));
}

/// A server that serves no parts cannot continue anything. Progress recorded for it would block
/// the download (`ranges-refused`) where the next attempt simply starts over.
#[tokio::test]
async fn nothing_is_recorded_for_a_server_without_ranges() {
    let length = 2000;
    let server = Server::start(payload(length), 1000, Ends::Broken, false).await;
    let directory = tempfile::tempdir().expect("temporary directory");
    let part_path = directory.path().join("payload.part");
    let ledger = Arc::new(Ledger::default());
    let id = ChunkId::new();
    let result = attempt(&server, &part_path, id, length, false, &ledger).await;
    assert_transient(result, "download.network_failed");
    assert_eq!(ledger.committed(id), None);
}

/// A `POST` is not asked for the rest, so nothing is recorded that the next one could not use.
#[tokio::test]
async fn nothing_is_recorded_for_a_post() {
    let length = 2 * MIB;
    let server = Server::start(payload(length), MIB, Ends::Broken, true).await;
    let directory = tempfile::tempdir().expect("temporary directory");
    let ledger = Arc::new(Ledger::default());
    let id = ChunkId::new();
    let mut request = DownloadRequest::get(
        server.url(),
        directory.path().join("payload.part"),
        Some(length as u64),
        vec![whole(id, length, 0)],
    );
    request.use_ranges = true;
    request.method = rd_core::ReplayMethod::Post;
    let result = engine()
        .download(
            request,
            Arc::clone(&ledger) as Arc<dyn CheckpointSink>,
            CancellationToken::new(),
        )
        .await;
    assert!(result.is_err(), "{result:?}");
    assert_eq!(ledger.committed(id), None);
}

/// A mirror whose connection breaks hands its chunk on from the last byte it delivered where a
/// checksum of the whole file will prove the two parts, and from its start where none does.
#[tokio::test]
async fn the_next_mirror_goes_on_only_where_a_checksum_proves_the_file() {
    second_mirror_starts_at(true, MIB).await;
    second_mirror_starts_at(false, 0).await;
}

async fn second_mirror_starts_at(whole_file_hash: bool, start: usize) {
    let length = 2 * MIB;
    let content = payload(length);
    let broken = Server::start(content.clone(), MIB, Ends::Broken, true).await;
    let honest = Server::start(content.clone(), length, Ends::Broken, true).await;
    let directory = tempfile::tempdir().expect("temporary directory");
    let part_path = directory.path().join("payload.part");
    let source = |position: u32, server: &Server| SourceEndpoint {
        position,
        url: server.url(),
        headers: Vec::new(),
        credential_withheld: false,
        via: None,
    };
    let outcome = engine()
        .download_from_sources(
            MultiSourceRequest {
                part_path: part_path.clone(),
                total_bytes: length as u64,
                chunks: vec![whole(ChunkId::new(), length, 0)],
                sources: vec![source(0, &broken), source(1, &honest)],
                parallel_sources: 1,
                pieces: None,
                unverified: HashMap::new(),
                whole_file_hash,
            },
            Arc::new(Ledger::default()),
            CancellationToken::new(),
        )
        .await
        .expect("the second mirror finishes the file");
    assert_eq!(outcome, DownloadOutcome::Complete);
    assert_eq!(broken.starts(), [Some(0)]);
    assert_eq!(honest.starts(), [Some(start)]);
    let written = tokio::fs::read(&part_path).await.expect("part");
    assert!(written == content, "{} bytes arrived", written.len());
}

/// Axis A of the recovery matrix for `http.after_part_sync` on the way out of a broken
/// connection: synced, not recorded, so the next attempt fetches those bytes again.
#[cfg(feature = "failpoints")]
#[tokio::test]
async fn a_crash_while_a_broken_transfer_is_recorded_falls_back_to_the_older_checkpoint() {
    let length = MIB + MIB / 2;
    let content = payload(length);
    let server = Server::start(content.clone(), MIB, Ends::Broken, true).await;
    let directory = tempfile::tempdir().expect("temporary directory");
    let part_path = directory.path().join("payload.part");
    let ledger = Arc::new(Ledger::default());
    let id = ChunkId::new();
    let guard = rd_core::failpoint::FailpointGuard::once("http.after_part_sync");
    let result = attempt(&server, &part_path, id, length, true, &ledger).await;
    assert_transient(result, "download.crash_point");
    assert!(guard.fired(), "the crash point was never reached");
    drop(guard);
    assert_eq!(ledger.committed(id), None);

    let again = attempt(&server, &part_path, id, length, true, &ledger).await;
    assert_transient(again, "download.network_failed");
    let outcome = attempt(&server, &part_path, id, length, true, &ledger)
        .await
        .expect("the rest fits one connection");
    assert_eq!(outcome, DownloadOutcome::Complete);
    assert_eq!(server.starts(), [Some(0), Some(0), Some(MIB)]);
    let written = tokio::fs::read(&part_path).await.expect("part");
    assert!(written == content, "{} bytes arrived", written.len());
}
