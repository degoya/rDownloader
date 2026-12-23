//! A server that limits one client's connections (RD-1600-09): past the limit it refuses one
//! more chunk with `503` while it serves the others, as a hoster limiting an account does, or
//! with the JSON answer of a provider that takes its account in the address (RD-1630-08).

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use anyhow::Result;
use async_trait::async_trait;
use axum::{
    Router,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use rd_core::ChunkId;
use rd_limits::ScopedLimiter;
use tokio_util::sync::CancellationToken;

use crate::{
    CheckpointSink, ChunkSpec, DownloadEngine, DownloadOutcome, DownloadRequest, QueryCredential,
};

const PAYLOAD: &[u8; 32] = b"0123456789abcdefghijklmnopqrstuv";

struct NoCheckpoint;

#[async_trait]
impl CheckpointSink for NoCheckpoint {
    async fn commit(&self, _chunk_id: ChunkId, _committed_offset: u64) -> Result<()> {
        Ok(())
    }
}

struct Limited {
    limit: usize,
    /// Refuses as a provider that answers in JSON does, under status 200 (RD-1630-08).
    json: bool,
    open: AtomicUsize,
    peak: AtomicUsize,
    refused: AtomicUsize,
}

async fn serve(State(server): State<Arc<Limited>>, headers: HeaderMap) -> Response {
    let now = server.open.fetch_add(1, Ordering::SeqCst) + 1;
    if now > server.limit {
        server.open.fetch_sub(1, Ordering::SeqCst);
        server.refused.fetch_add(1, Ordering::SeqCst);
        if server.json {
            return r#"{"code":429,"message":"Too many open connections"}"#.into_response();
        }
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    server.peak.fetch_max(now, Ordering::SeqCst);
    // Long enough that the chunks overlap.
    tokio::time::sleep(Duration::from_millis(150)).await;
    let (start, end) = headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("bytes="))
        .and_then(|value| value.split_once('-'))
        .map_or((0, PAYLOAD.len() - 1), |(start, end)| {
            (
                start.parse().unwrap_or(0),
                end.parse::<usize>()
                    .unwrap_or(PAYLOAD.len() - 1)
                    .min(PAYLOAD.len() - 1),
            )
        });
    let mut response_headers = HeaderMap::new();
    response_headers.insert(
        header::CONTENT_RANGE,
        HeaderValue::from_str(&format!("bytes {start}-{end}/{}", PAYLOAD.len()))
            .expect("content range"),
    );
    let body = PAYLOAD[start..=end].to_vec();
    server.open.fetch_sub(1, Ordering::SeqCst);
    (StatusCode::PARTIAL_CONTENT, response_headers, body).into_response()
}

async fn limited(limit: usize, json: bool) -> (rd_testkit::TestServer, Arc<Limited>) {
    let state = Arc::new(Limited {
        limit,
        json,
        open: AtomicUsize::new(0),
        peak: AtomicUsize::new(0),
        refused: AtomicUsize::new(0),
    });
    let server = rd_testkit::serve(
        Router::new()
            .route("/file", get(serve))
            .with_state(Arc::clone(&state)),
    )
    .await;
    (server, state)
}

fn chunks(count: u64) -> Vec<ChunkSpec> {
    let size = PAYLOAD.len() as u64 / count;
    (0..count)
        .map(|index| ChunkSpec {
            id: ChunkId::new(),
            start: index * size,
            end: Some((index + 1) * size),
            committed: index * size,
        })
        .collect()
}

/// Four ranged chunks of the payload from `server`.
fn request(server: &rd_testkit::TestServer, path: &std::path::Path) -> DownloadRequest {
    let mut request = DownloadRequest::get(
        format!("http://{}/file", server.addr())
            .parse()
            .expect("fixture URL"),
        path.to_path_buf(),
        Some(PAYLOAD.len() as u64),
        chunks(4),
    );
    request.use_ranges = true;
    request
}

async fn download(
    server: &rd_testkit::TestServer,
    path: &std::path::Path,
) -> Result<DownloadOutcome, crate::HttpDownloadError> {
    // The host whose JSON answers count as refusals; over `http` nothing is sent to it.
    let query = QueryCredential::new(
        vec!["127.0.0.1".to_owned()],
        ("userid".to_owned(), "somebody".to_owned()),
        ("apikey".to_owned(), "a-test-key".to_owned().into()),
    );
    DownloadEngine::new(reqwest::Client::new(), ScopedLimiter::unlimited())
        .with_query_credential(Some(Arc::new(query)))
        .download(
            request(server, path),
            Arc::new(NoCheckpoint),
            CancellationToken::new(),
        )
        .await
}

/// Four chunks, two connections: the refused chunks wait for the others and the file
/// completes, never more than two at once.
#[tokio::test]
async fn refused_chunks_wait_for_a_connection_of_their_own_file() {
    for json in [false, true] {
        let (server, state) = limited(2, json).await;
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("limited.part");

        let outcome = download(&server, &path)
            .await
            .expect("the file completes within the server's connections");
        assert_eq!(outcome, DownloadOutcome::Complete);
        assert_eq!(tokio::fs::read(&path).await.expect("part"), PAYLOAD);
        assert!(
            state.refused.load(Ordering::SeqCst) >= 1,
            "the limit was met"
        );
        assert!(state.peak.load(Ordering::SeqCst) <= 2);
    }
}

/// A `503` with nothing else of the file in flight is no limit this file can wait out.
#[tokio::test]
async fn a_503_for_every_chunk_still_fails_the_file() {
    for json in [false, true] {
        let (server, _) = limited(0, json).await;
        let directory = tempfile::tempdir().expect("temporary directory");
        let outcome = download(&server, &directory.path().join("down.part")).await;
        assert!(
            matches!(&outcome, Err(error) if super::failure::is_connection_refused(error)),
            "{outcome:?}"
        );
    }
}
