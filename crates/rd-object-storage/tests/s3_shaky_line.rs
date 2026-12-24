//! A service that falls silent or breaks off (RD-1650-18): a stop ends the wait for a first
//! answer and closes the connection, and a broken download goes on where it stopped.

mod support;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, Method, StatusCode},
    response::Response,
};
use futures_util::StreamExt;
use rd_core::{ObjectAddressing, ObjectCredentialSource, ObjectStorageProvider};
use rd_db::NewObjectStorageProfile;
use rd_scheduler::{RunLimits, RunOutcome};
use rd_testkit::{lock, payload, respond};
use support::{Harness, fetched, serve};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

const BUCKET: &str = "shaky-bucket";
const LENGTH: usize = 1024 * 1024;
/// The longest a stopped transfer may take. The service here stays silent for good, and the
/// configured timeout is a minute.
const STOPPED_WITHIN: Duration = Duration::from_secs(2);
/// For a state that has to come; far above what it takes.
const DEADLINE: Duration = Duration::from_secs(20);

#[derive(Clone, Default)]
struct Service {
    /// Never answers this method.
    silent_on: Arc<Mutex<Option<Method>>>,
    /// Breaks every body off after this many bytes.
    breaks_after: Arc<Mutex<Option<usize>>>,
    /// The object was replaced: another `ETag`.
    replaced: Arc<Mutex<bool>>,
    /// Answers a ranged read with the whole object.
    ignores_ranges: Arc<Mutex<bool>>,
    /// The first byte of every ranged read.
    starts: Arc<Mutex<Vec<usize>>>,
    /// A request that gets no answer has arrived.
    asked: Arc<Notify>,
    /// The client has given up such a request and closed its connection.
    hung_up: Arc<Notify>,
}

/// Tells when the request it belongs to is dropped, which the server does once the client is gone.
struct HungUp(Arc<Notify>);

impl Drop for HungUp {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

async fn handle(State(service): State<Service>, method: Method, headers: HeaderMap) -> Response {
    let silent = lock(&service.silent_on).as_ref() == Some(&method);
    if silent {
        let _given_up = HungUp(Arc::clone(&service.hung_up));
        service.asked.notify_one();
        std::future::pending::<()>().await;
    }
    let content = payload(LENGTH);
    let mut answer = vec![
        (
            "etag",
            if *lock(&service.replaced) {
                "\"v2\"".to_owned()
            } else {
                "\"v1\"".to_owned()
            },
        ),
        ("last-modified", "Sun, 27 Sep 2026 10:00:00 GMT".to_owned()),
        ("accept-ranges", "bytes".to_owned()),
    ];
    if method == Method::HEAD {
        answer.push(("content-length", LENGTH.to_string()));
        return respond(StatusCode::OK, &answer, Body::empty());
    }
    let start = headers
        .get("range")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("bytes="))
        .and_then(|value| value.split('-').next()?.parse::<usize>().ok())
        .filter(|_| !*lock(&service.ignores_ranges));
    let status = match start {
        Some(start) => {
            lock(&service.starts).push(start);
            answer.push((
                "content-range",
                format!("bytes {start}-{}/{LENGTH}", LENGTH - 1),
            ));
            StatusCode::PARTIAL_CONTENT
        }
        None => StatusCode::OK,
    };
    let rest = content[start.unwrap_or(0)..].to_vec();
    answer.push(("content-length", rest.len().to_string()));
    let breaks_after = *lock(&service.breaks_after);
    match breaks_after.filter(|limit| *limit < rest.len()) {
        Some(limit) => {
            let arrives = futures_util::stream::iter([Ok(Bytes::from(rest[..limit].to_vec()))]);
            // The pause lets the server send what it has before the connection ends.
            let breaks = futures_util::stream::once(async {
                tokio::time::sleep(Duration::from_millis(200)).await;
                Err(std::io::Error::from(std::io::ErrorKind::ConnectionReset))
            });
            respond(status, &answer, Body::from_stream(arrives.chain(breaks)))
        }
        None => respond(status, &answer, rest),
    }
}

async fn harness(service: &Service) -> (rd_testkit::TestServer, Harness) {
    let server = serve(Router::new().fallback(handle).with_state(service.clone())).await;
    let harness = Harness::start(
        NewObjectStorageProfile {
            name: "shaky".to_owned(),
            provider: ObjectStorageProvider::S3,
            endpoint: Some(format!("http://{}", server.addr())),
            region: Some("us-east-1".to_owned()),
            bucket: Some(BUCKET.to_owned()),
            addressing: ObjectAddressing::Path,
            credential_source: ObjectCredentialSource::Static,
            access_key_id: Some("AKIDEXAMPLE".to_owned()),
            account: None,
            ambient_custom_endpoint: false,
            secret_ref: None,
            session_token_ref: None,
            checksums: false,
            enabled: true,
        },
        Some("wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"),
        "s3",
        BUCKET,
    )
    .await;
    (server, harness)
}

async fn run(
    harness: &Harness,
    file: &rd_core::DownloadFile,
    package: &rd_core::DownloadPackage,
    cancellation: CancellationToken,
) -> anyhow::Result<RunOutcome> {
    rd_object_storage::build(harness.service.clone())
        .run(
            file,
            package,
            cancellation,
            RunLimits {
                max_parallel_requests: 0,
                bandwidth: rd_limits::ScopedLimiter::unlimited(),
                address_policy: None,
            },
        )
        .await
}

async fn part_path(harness: &Harness, file: &rd_core::DownloadFile) -> std::path::PathBuf {
    let root = rd_files::StorageRoot::download_destination(harness.destination())
        .await
        .expect("root");
    rd_files::part_path(&root, file.id).await.expect("part")
}

/// The `HEAD` before a transfer and the `GET` that starts it: a stop ends either wait, and the
/// service sees the connection close.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_does_not_wait_for_a_first_answer() {
    for silent_on in [Method::HEAD, Method::GET] {
        let service = Service::default();
        *lock(&service.silent_on) = Some(silent_on.clone());
        let (_server, harness) = harness(&service).await;
        let (file, package) = harness.queue("movie.mkv", "movie.mkv").await;
        let cancellation = CancellationToken::new();
        let running = run(&harness, &file, &package, cancellation.clone());
        tokio::pin!(running);
        tokio::select! {
            ended = &mut running => panic!("the transfer ended by itself: {ended:?}"),
            asked = tokio::time::timeout(DEADLINE, service.asked.notified()) => {
                asked.expect("the request never arrived");
            }
        }
        cancellation.cancel();
        let outcome = tokio::time::timeout(STOPPED_WITHIN, running)
            .await
            .expect("the stop waited for the service")
            .expect("run");
        assert!(
            matches!(outcome, RunOutcome::Stopped),
            "{silent_on}: {outcome:?}"
        );
        tokio::time::timeout(DEADLINE, service.hung_up.notified())
            .await
            .expect("the connection stayed open");
        assert!(
            !part_path(&harness, &file).await.exists(),
            "{silent_on}: a transfer without a byte left a part file"
        );
    }
}

/// Every connection breaks after 100 kB, until the store's own few repeats are used up. What
/// arrived is recorded, and the next attempt asks for the rest alone.
#[tokio::test(flavor = "multi_thread")]
async fn a_broken_download_goes_on_where_it_stopped() {
    let service = Service::default();
    *lock(&service.breaks_after) = Some(100_000);
    let (_server, harness) = harness(&service).await;
    let (file, package) = harness.queue("movie.mkv", "movie.mkv").await;
    let broken = run(&harness, &file, &package, CancellationToken::new()).await;
    assert!(
        !matches!(broken, Ok(RunOutcome::Fetched { .. } | RunOutcome::Stopped)),
        "{broken:?}"
    );
    let part = part_path(&harness, &file).await;
    let arrived = tokio::fs::metadata(&part).await.expect("part file").len();
    let row = harness
        .database
        .get_download(file.id)
        .await
        .expect("read")
        .expect("row");
    assert!(arrived > 0, "nothing arrived");
    assert_eq!(row.committed_bytes.get(), arrived);

    *lock(&service.breaks_after) = None;
    lock(&service.starts).clear();
    let outcome = run(&harness, &row, &package, CancellationToken::new())
        .await
        .expect("run");
    let written = tokio::fs::read(fetched(&outcome)).await.expect("part file");
    assert!(
        written == payload(LENGTH),
        "{} bytes arrived",
        written.len()
    );
    let starts = lock(&service.starts).clone();
    assert_eq!(starts, [usize::try_from(arrived).expect("fits")]);
}

/// What a broken download kept is given up where it cannot be continued, and the object is
/// fetched from its start in the same attempt.
#[tokio::test(flavor = "multi_thread")]
async fn a_kept_part_that_cannot_be_continued_starts_over() {
    for replaced in [true, false] {
        let service = Service::default();
        *lock(&service.breaks_after) = Some(100_000);
        let (_server, harness) = harness(&service).await;
        let (file, package) = harness.queue("movie.mkv", "movie.mkv").await;
        // How it ends is the other test's subject.
        let _ = run(&harness, &file, &package, CancellationToken::new()).await;
        let row = harness
            .database
            .get_download(file.id)
            .await
            .expect("read")
            .expect("row");
        assert!(row.committed_bytes.get() > 0, "nothing was kept");

        *lock(&service.breaks_after) = None;
        *lock(&service.replaced) = replaced;
        *lock(&service.ignores_ranges) = !replaced;
        let outcome = run(&harness, &row, &package, CancellationToken::new())
            .await
            .expect("run");
        let written = tokio::fs::read(fetched(&outcome)).await.expect("part file");
        assert!(
            written == payload(LENGTH),
            "{} bytes arrived",
            written.len()
        );
    }
}
