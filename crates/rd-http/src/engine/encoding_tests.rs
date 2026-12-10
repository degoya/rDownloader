//! A server that labels a stored `.gz` `Content-Encoding: gzip` (RD-1560-04).
//!
//! The common misconfiguration: the file is a gzip archive, and the server says so in the
//! encoding header instead of the content type. A range of it is a slice of the archive, not a
//! gzip stream; a client that decodes wrote the decoded bytes at the archive's offsets, or
//! failed on a slice that starts mid-stream. The transfer client hands the bytes over as sent,
//! and the plugin client of the same pool still decodes.

use std::{io::Write as _, sync::Arc};

use anyhow::Result;
use async_trait::async_trait;
use axum::{
    Router,
    http::{HeaderMap, HeaderValue},
    response::{IntoResponse, Response},
    routing::get,
};
use flate2::{Compression, write::GzEncoder};
use rd_core::ChunkId;
use rd_limits::ScopedLimiter;
use reqwest::{StatusCode, cookie::Jar, header};
use tokio_util::sync::CancellationToken;

use super::{CheckpointSink, DownloadEngine, DownloadOutcome, DownloadRequest};
use crate::{ChunkSpec, ClientContext, ClientKey, ClientPool};

struct NoCheckpoint;

#[async_trait]
impl CheckpointSink for NoCheckpoint {
    async fn commit(&self, _chunk_id: ChunkId, _committed_offset: u64) -> Result<()> {
        Ok(())
    }
}

/// The archive's content, compressible enough that decoding changes its length many times.
fn plain() -> Vec<u8> {
    b"rDownloader keeps the bytes a server sends.\n".repeat(2_000)
}

/// The file as the server stores it: a gzip archive of [`plain`].
fn archive() -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&plain()).expect("compress");
    encoder.finish().expect("compress")
}

/// The stored archive behind every answer labelled `Content-Encoding: gzip`: `206` and the
/// slice for a range, `200` and all of it without one.
fn labelled_gzip(file: &[u8], headers: &HeaderMap) -> Response {
    let mut answer = HeaderMap::new();
    answer.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    answer.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    let range = headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("bytes="))
        .and_then(|value| value.split_once('-'));
    let Some((start, end)) = range else {
        return (StatusCode::OK, answer, file.to_vec()).into_response();
    };
    let start = start.parse::<usize>().expect("range start");
    let end = end.parse::<usize>().expect("range end");
    answer.insert(
        header::CONTENT_RANGE,
        HeaderValue::from_str(&format!("bytes {start}-{end}/{}", file.len()))
            .expect("content range"),
    );
    (
        StatusCode::PARTIAL_CONTENT,
        answer,
        file[start..=end].to_vec(),
    )
        .into_response()
}

async fn archive_server(file: Arc<Vec<u8>>) -> rd_testkit::TestServer {
    rd_testkit::serve(Router::new().route(
        "/archive.tar.gz",
        get(move |headers: HeaderMap| {
            let file = Arc::clone(&file);
            async move { labelled_gzip(&file, &headers) }
        }),
    ))
    .await
}

fn context() -> ClientContext {
    ClientContext {
        key: ClientKey {
            proxy_profile_id: None,
            account_id: None,
            cookie_ref: None,
            auth_profile_id: None,
            auth_revision: 0,
            replay_scope: None,
            tls_revision: 0,
            address_policy: None,
        },
        proxy: None,
        proxy_credentials: None,
        cookie_jar: Arc::new(Jar::default()),
        custom_ca_pem: Vec::new(),
        auth: None,
        replay_scope: None,
    }
}

/// Fails without `no_gzip()` on the transfer client: the first range decodes into more bytes
/// than it may hold, the second is no gzip stream at all.
#[tokio::test]
async fn ranges_labelled_gzip_land_byte_for_byte_as_the_source() {
    let file = Arc::new(archive());
    let total = file.len() as u64;
    let server = archive_server(Arc::clone(&file)).await;
    let client = ClientPool::default()
        .get_or_create_transfer(context())
        .await
        .expect("transfer client");
    let directory = tempfile::tempdir().expect("temporary directory");
    let part_path = directory.path().join("archive.tar.gz.part");
    let half = total / 2;
    let chunks = [(0, half), (half, total)]
        .into_iter()
        .map(|(start, end)| ChunkSpec {
            id: ChunkId::new(),
            start,
            end: Some(end),
            committed: start,
        })
        .collect();
    let mut request = DownloadRequest::get(
        server.url("/archive.tar.gz").parse().expect("fixture URL"),
        part_path.clone(),
        Some(total),
        chunks,
    );
    request.use_ranges = true;
    request.etag = Some("\"archive\"".to_owned());

    let outcome = DownloadEngine::new(client, ScopedLimiter::unlimited())
        .download(request, Arc::new(NoCheckpoint), CancellationToken::new())
        .await
        .expect("the ranges are written as sent");

    assert_eq!(outcome, DownloadOutcome::Complete);
    let written = tokio::fs::read(&part_path).await.expect("read part file");
    assert!(written == *file, "the part file is the stored archive");
}

/// The plugin client of the same pool keeps decoding: a page or an API answer is read as text.
#[tokio::test]
async fn the_plugin_client_still_decodes_a_gzip_answer() {
    let server = archive_server(Arc::new(archive())).await;
    let client = ClientPool::default()
        .get_or_create(context())
        .await
        .expect("plugin client");
    let body = client
        .get(server.url("/archive.tar.gz"))
        .send()
        .await
        .expect("answer")
        .bytes()
        .await
        .expect("body");
    assert!(
        body.as_ref() == plain().as_slice(),
        "the body arrives decoded"
    );
}
