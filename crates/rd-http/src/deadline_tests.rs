//! A server that says nothing (RD-1620-13): the probe and the look at a page end on their own,
//! and one that answers late but in time is waited for.

use std::{future::Future, time::Duration};

use axum::{Router, body::Body, response::IntoResponse, routing::get};
use rd_core::FailureKind;
use reqwest::{Client, StatusCode, header};

use super::peek_within;
use crate::{HttpDownloadError, deadlines::ProbeDeadlines, probe::probe_answer};

/// The deadline these tests give a server that stays silent.
const SHORT: Duration = Duration::from_millis(300);
/// Far above [`SHORT`]: what a server gets that does answer.
const LONG: Duration = Duration::from_secs(60);
/// How late the slow server answers.
const LATE: Duration = Duration::from_millis(700);
const LIMIT: usize = 4096;

/// Panics when `work` does not end by itself.
async fn ends<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(20), work)
        .await
        .expect("it waited on the server without an end")
}

fn url(server: &rd_testkit::TestServer, path: &str) -> url::Url {
    server.url(path).parse().expect("fixture URL")
}

/// Refuses the `HEAD`, then holds the `GET` without an answer.
async fn silent_server() -> rd_testkit::TestServer {
    rd_testkit::serve(
        Router::new().route(
            "/file",
            get(|| async { std::future::pending::<StatusCode>().await })
                .head(|| async { StatusCode::METHOD_NOT_ALLOWED }),
        ),
    )
    .await
}

#[tokio::test]
async fn a_probe_without_an_answer_fails_and_may_be_tried_again() {
    let server = silent_server().await;
    let deadlines = ProbeDeadlines {
        head: LONG,
        answer: SHORT,
    };
    let answer = ends(probe_answer(
        &Client::new(),
        url(&server, "/file"),
        &[],
        deadlines,
    ))
    .await;
    match answer.map(|(probe, _)| probe) {
        Err(HttpDownloadError::Failure(failure)) => {
            assert!(
                matches!(failure.category, FailureKind::Transient { .. }),
                "{failure:?}"
            );
            assert_eq!(failure.code.as_deref(), Some("download.network_failed"));
        }
        other => panic!("a transient failure was expected, got {other:?}"),
    }
}

#[tokio::test]
async fn a_probe_waits_for_an_answer_that_comes_late() {
    let server = rd_testkit::serve(
        Router::new().route(
            "/file",
            get(|| async {
                tokio::time::sleep(LATE).await;
                (
                    StatusCode::PARTIAL_CONTENT,
                    [(header::CONTENT_RANGE, "bytes 0-0/2069")],
                    "x",
                )
                    .into_response()
            })
            .head(|| async { StatusCode::METHOD_NOT_ALLOWED }),
        ),
    )
    .await;
    let (probe, _) = ends(probe_answer(
        &Client::new(),
        url(&server, "/file"),
        &[],
        ProbeDeadlines::PROBE,
    ))
    .await
    .expect("the late answer counts");
    assert_eq!(probe.total_bytes, Some(2069));
}

#[tokio::test]
async fn a_page_that_never_comes_leaves_no_text() {
    let server = silent_server().await;
    let text = ends(peek_within(
        &Client::new(),
        url(&server, "/file"),
        &[],
        LIMIT,
        SHORT,
    ))
    .await;
    assert_eq!(text, None);
}

#[tokio::test]
async fn a_page_that_breaks_off_is_quoted_as_far_as_it_came() {
    use futures_util::StreamExt as _;

    let server = rd_testkit::serve(Router::new().route(
        "/page",
        get(|| async {
            let begun = futures_util::stream::iter([Ok::<_, std::io::Error>(
                "<p>Please wait 30 minutes</p>",
            )]);
            Body::from_stream(begun.chain(futures_util::stream::pending()))
        }),
    ))
    .await;
    // Long enough for the text to arrive on a loaded machine; the page never ends by itself.
    let text = ends(peek_within(
        &Client::new(),
        url(&server, "/page"),
        &[],
        LIMIT,
        Duration::from_secs(3),
    ))
    .await;
    assert_eq!(text.as_deref(), Some("Please wait 30 minutes"));
}
