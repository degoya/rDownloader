//! A server that goes quiet (RD-1560-04): the chunk ends within the stall deadline with a
//! transient failure, and a pause during the silence comes back at once.

use std::{sync::Arc, time::Duration};

use anyhow::Result;
use async_trait::async_trait;
use axum::{Router, body::Body, response::Response, routing::get};
use rd_core::{ChunkId, FailureKind};
use rd_limits::ScopedLimiter;
use reqwest::{StatusCode, header};
use tokio_util::sync::CancellationToken;

use super::{CheckpointSink, DownloadEngine, DownloadOutcome, DownloadRequest, HttpDownloadError};
use crate::ChunkSpec;

/// The length every fixture announces and none delivers.
const SIZE: u64 = 1024;
/// The deadline these tests give the engine in place of [`super::STALL_TIMEOUT`].
const STALL: Duration = Duration::from_millis(300);
/// The longest a run may take: the criterion's bound for a pause, and far above [`STALL`].
const BOUND: Duration = Duration::from_secs(5);

struct NoCheckpoint;

#[async_trait]
impl CheckpointSink for NoCheckpoint {
    async fn commit(&self, _chunk_id: ChunkId, _committed_offset: u64) -> Result<()> {
        Ok(())
    }
}

/// The headers of a file, then nothing: the connection stays open and the body never comes.
async fn silent_after_headers() -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, SIZE)
        .body(Body::from_stream(futures_util::stream::pending::<
            Result<bytes::Bytes, std::io::Error>,
        >()))
        .expect("fixture response")
}

/// A connection accepted and never answered.
async fn silent_before_headers() -> Response {
    std::future::pending().await
}

async fn silent_server() -> rd_testkit::TestServer {
    rd_testkit::serve(
        Router::new()
            .route("/after-headers", get(silent_after_headers))
            .route("/before-headers", get(silent_before_headers)),
    )
    .await
}

/// Downloads `path` of `server` into a fresh directory; panics when the run outlasts [`BOUND`].
async fn run(
    engine: DownloadEngine,
    server: &rd_testkit::TestServer,
    path: &str,
    cancellation: CancellationToken,
) -> Result<DownloadOutcome, HttpDownloadError> {
    let directory = tempfile::tempdir().expect("temporary directory");
    let request = DownloadRequest::get(
        server.url(path).parse().expect("fixture URL"),
        directory.path().join("payload.part"),
        Some(SIZE),
        vec![ChunkSpec {
            id: ChunkId::new(),
            start: 0,
            end: Some(SIZE),
            committed: 0,
        }],
    );
    tokio::time::timeout(
        BOUND,
        engine.download(request, Arc::new(NoCheckpoint), cancellation),
    )
    .await
    .expect("the download came back within the bound")
}

fn assert_stalled(result: Result<DownloadOutcome, HttpDownloadError>) {
    match result {
        Err(HttpDownloadError::Failure(failure)) => {
            assert!(
                matches!(failure.category, FailureKind::Transient { .. }),
                "a stall is worth another attempt: {failure:?}"
            );
            assert_eq!(failure.code.as_deref(), Some("download.network_failed"));
        }
        other => panic!("expected a transient failure, got {other:?}"),
    }
}

fn engine() -> DownloadEngine {
    DownloadEngine::new(reqwest::Client::new(), ScopedLimiter::unlimited())
        .with_stall_timeout(STALL)
}

#[tokio::test]
async fn a_body_that_never_comes_ends_as_a_transient_failure_within_the_deadline() {
    let server = silent_server().await;
    assert_stalled(
        run(
            engine(),
            &server,
            "/after-headers",
            CancellationToken::new(),
        )
        .await,
    );
}

#[tokio::test]
async fn an_answer_that_never_comes_ends_as_a_transient_failure_within_the_deadline() {
    let server = silent_server().await;
    assert_stalled(
        run(
            engine(),
            &server,
            "/before-headers",
            CancellationToken::new(),
        )
        .await,
    );
}

/// A pause while the server is silent, under the default deadline, which no test waits for.
async fn paused_during_silence(path: &str) {
    let server = silent_server().await;
    let cancellation = CancellationToken::new();
    let pause = cancellation.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        pause.cancel();
    });
    let engine = DownloadEngine::new(reqwest::Client::new(), ScopedLimiter::unlimited());
    let outcome = run(engine, &server, path, cancellation)
        .await
        .expect("a pause is no failure");
    assert_eq!(outcome, DownloadOutcome::Paused);
}

#[tokio::test]
async fn a_pause_while_the_body_is_silent_comes_back_at_once() {
    paused_during_silence("/after-headers").await;
}

#[tokio::test]
async fn a_pause_while_the_answer_is_outstanding_comes_back_at_once() {
    paused_during_silence("/before-headers").await;
}
