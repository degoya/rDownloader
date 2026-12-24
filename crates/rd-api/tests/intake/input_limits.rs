//! What one request may carry (RD-1560-09): the small default body limit, every upload route of
//! the native surface with the large one, and the package name, password and link counts a
//! request that creates something is held to -- the same as a rename.
//!
//! The upload routes are the list in the job file, read off the router: every route whose
//! handler takes a multipart form, a base64 file, raw bytes or an exported document. The
//! compatibility adapters' two are in `sources::compat_upload_limits`.

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use serde_json::{Value, json};

use crate::common::{self, CAPTURE_BEARER, get_json, post_json, send, test_router};

const MIB: usize = 1024 * 1024;
/// Over the 2 MiB default, far under the 65 MiB of an upload route.
const PADDING: usize = 3 * MIB;
const JSON: &str = "application/json";
const OCTETS: &str = "application/octet-stream";

/// `document` followed by three MiB of whitespace: the same JSON document, three MiB long.
fn padded(document: &Value, padding: usize) -> Vec<u8> {
    let mut body = document.to_string().into_bytes();
    body.resize(body.len() + padding, b' ');
    body
}

fn request(
    method: &str,
    uri: &str,
    bearer: Option<&str>,
    content_type: &str,
    body: Vec<u8>,
) -> Request<Body> {
    let mut builder = common::request_to(method, uri).header(header::CONTENT_TYPE, content_type);
    if let Some(bearer) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    builder.body(Body::from(body)).expect("request")
}

/// The handler read the whole body: no limit refused it, and the request reached the handler.
fn assert_read_whole(what: &str, status: StatusCode, answer: &Value) {
    assert_ne!(status, StatusCode::PAYLOAD_TOO_LARGE, "{what}: {answer}");
    for refused in ["request.body_too_large", "request.multipart_invalid"] {
        assert_ne!(answer["code"], refused, "{what}: {answer}");
    }
    assert!(
        ![401, 403, 404, 405, 415].contains(&status.as_u16()),
        "{what} did not reach its handler: {status} {answer}"
    );
}

/// The four import routes and a remote job read a base64 file; refused for its content, never
/// for its size.
#[tokio::test]
async fn every_base64_upload_route_takes_more_than_the_default() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let file = json!({ "file_name": "x.torrent", "content": "this is not base64!" });
    let account = "00000000-0000-7000-8000-000000000000";
    let remote_job = format!("/api/v1/accounts/{account}/remote-jobs");
    for (uri, document) in [
        ("/api/v1/containers/import", file.clone()),
        ("/api/v1/dlc/import", file.clone()),
        ("/api/v1/torrents/import", file.clone()),
        ("/api/v1/nzb/imports", file.clone()),
        (
            remote_job.as_str(),
            json!({ "container": "this is not base64!" }),
        ),
    ] {
        let body = padded(&document, PADDING);
        let (status, answer) = send(&router, request("POST", uri, None, JSON, body)).await;
        assert_read_whole(uri, status, &answer);
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {answer}");
        assert_eq!(answer["code"], "container.base64_invalid", "{uri}");
    }
}

/// The exported documents an import reads, the plugin packages and the agent's file hand-over:
/// each answers for what the body says, not for how long it is.
#[tokio::test]
async fn every_document_and_package_upload_route_takes_more_than_the_default() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let empty = || padded(&json!({}), PADDING);
    let uploads: Vec<(&str, Option<&str>, &str, Vec<u8>)> = vec![
        ("/api/v1/settings/import", None, JSON, empty()),
        ("/api/v1/settings/import/preview", None, JSON, empty()),
        ("/api/v1/routing/import", None, JSON, empty()),
        ("/api/v1/automations/import", None, JSON, empty()),
        ("/api/v1/link-filters/import", None, JSON, empty()),
        ("/api/v1/subscriptions/import", None, JSON, empty()),
        ("/api/v1/streams/import", None, JSON, empty()),
        ("/api/v1/site-rules/import", None, JSON, empty()),
        ("/api/v1/site-rules/import/preview", None, JSON, empty()),
        ("/api/v1/plugins/install", None, OCTETS, vec![0; PADDING]),
        ("/api/v1/plugins/preview", None, OCTETS, vec![0; PADDING]),
        (
            "/api/v1/capture/file",
            Some(CAPTURE_BEARER),
            JSON,
            padded(&json!({ "content": "this is not base64!" }), PADDING),
        ),
    ];
    for (uri, bearer, content_type, body) in uploads {
        let (status, answer) =
            send(&router, request("POST", uri, bearer, content_type, body)).await;
        assert_read_whole(uri, status, &answer);
    }
}

/// A restore chunk of three MiB is written whole.
#[tokio::test]
async fn a_restore_chunk_takes_more_than_the_default() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let (status, created) = post_json(&router, "/api/v1/backups/restore/uploads", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().expect("upload id");

    let uri = format!("/api/v1/backups/restore/uploads/{id}?offset=0");
    let chunk = vec![7_u8; PADDING];
    let (status, answer) = send(&router, request("PUT", &uri, None, OCTETS, chunk)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["size"], PADDING, "{answer}");
}

/// The agent's NZB drop is multipart only: the form is read to its end, past three MiB, before
/// its `priority` is refused.
#[tokio::test]
async fn the_agent_s_nzb_drop_takes_more_than_the_default() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let boundary = "rdlimitboundary";
    let mut body =
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"padding\"\r\n\r\n")
            .into_bytes();
    body.resize(body.len() + PADDING, b'x');
    body.extend_from_slice(
        format!(
            "\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"priority\"\r\n\r\nbogus\r\n--{boundary}--\r\n"
        )
        .as_bytes(),
    );
    let content_type = format!("multipart/form-data; boundary={boundary}");
    let (status, answer) = send(
        &router,
        request(
            "POST",
            "/api/v1/capture/nzb",
            Some(CAPTURE_BEARER),
            &content_type,
            body,
        ),
    )
    .await;
    assert_read_whole("/api/v1/capture/nzb", status, &answer);
    assert_eq!(answer["code"], "nzb.priority_invalid", "{answer}");
}

/// Every other route reads two MiB: three are refused with the code and the route's own limit,
/// one and a half still go through.
#[tokio::test]
async fn a_json_route_refuses_three_mib_with_its_own_limit() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;

    let download = json!({ "url": "https://example.com/file.bin" });
    let refused = request(
        "POST",
        "/api/v1/downloads",
        None,
        JSON,
        padded(&download, PADDING),
    );
    let (status, answer) = send(&router, refused).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{answer}");
    assert_eq!(answer["code"], "request.body_too_large", "{answer}");
    assert_eq!(answer["params"]["max_mib"], "2", "{answer}");
    assert_eq!(answer["params"]["max_bytes"], (2 * MIB).to_string());

    // A capture token gets no more than a session (the audit's case) on a capture route without
    // a limit of its own; `capture/batches` has one, below.
    let refused = request(
        "POST",
        "/api/v1/capture/clipboard",
        Some(CAPTURE_BEARER),
        JSON,
        padded(&json!({ "paused": true }), PADDING),
    );
    let (status, answer) = send(&router, refused).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{answer}");
    assert_eq!(answer["code"], "request.body_too_large", "{answer}");
    assert_eq!(answer["params"]["max_mib"], "2", "{answer}");

    let (_, downloads) = get_json(&router, "/api/v1/downloads").await;
    assert_eq!(downloads.as_array().map(Vec::len), Some(0), "{downloads}");

    // Under the default, a long body still reads: a check of every link, with nothing to check.
    let fits = request(
        "POST",
        "/api/v1/collector/candidates/check",
        None,
        JSON,
        padded(&json!({ "ids": null }), 3 * MIB / 2),
    );
    let (status, answer) = send(&router, fits).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{answer}");
}

/// The bounds of a rename hold when a package is created, on both ways in and for the MCP tools
/// behind them (`add_downloads`, `collect_links`); nothing is stored for a refused request.
#[tokio::test]
async fn a_package_is_named_within_the_bounds_of_a_rename_when_it_is_created() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let long_name = "a".repeat(201);

    let (status, answer) = post_json(
        &router,
        "/api/v1/downloads",
        json!({ "url": "https://example.com/file.bin", "package_name": long_name }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["code"], "package.name_length", "{answer}");
    assert_eq!(answer["params"]["max"], "200", "{answer}");

    let batch = |extra: Value| {
        let mut body = json!({ "text": "https://example.com/file.bin", "source": "manual" });
        if let (Some(body), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
            body.extend(extra.clone());
        }
        body
    };
    for (extra, code) in [
        (json!({ "package_name": long_name }), "package.name_length"),
        (
            json!({ "password": "x".repeat(1025) }),
            "package.password_length",
        ),
        (
            json!({ "password": "two\nlines" }),
            "package.password_length",
        ),
    ] {
        let (status, answer) = post_json(&router, "/api/v1/collector/batches", batch(extra)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(answer["code"], code, "{answer}");
    }

    let (_, downloads) = get_json(&router, "/api/v1/downloads").await;
    assert_eq!(downloads.as_array().map(Vec::len), Some(0), "{downloads}");
    let (_, packages) = get_json(&router, "/api/v1/collector/packages").await;
    assert_eq!(packages.as_array().map(Vec::len), Some(0), "{packages}");
}

/// A pasted text carries at most 10,000 links, and a check names at most 500 of them.
#[tokio::test]
async fn a_paste_and_a_check_have_a_bounded_number_of_links() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;

    let text = (0..=10_000)
        .map(|index| format!("https://example.com/{index}"))
        .collect::<Vec<_>>()
        .join("\n");
    let (status, answer) = post_json(
        &router,
        "/api/v1/collector/batches",
        json!({ "text": text, "source": "manual" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["code"], "collector.too_many_links", "{answer}");
    assert_eq!(answer["params"]["max"], "10000", "{answer}");
    let (_, packages) = get_json(&router, "/api/v1/collector/packages").await;
    assert_eq!(packages.as_array().map(Vec::len), Some(0), "{packages}");

    let ids: Vec<String> = (0..501)
        .map(|index| format!("00000000-0000-7000-8000-{index:012}"))
        .collect();
    let (status, answer) = post_json(
        &router,
        "/api/v1/collector/candidates/check",
        json!({ "ids": ids }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer["code"], "request.bulk_range", "{answer}");
}

/// A cookie set just under its 4 MiB bound reaches the check of both routes that take one: the
/// account form and the browser session's delivery. Netscape rows, so JSON doubles every tab and
/// line break, as it does for a real set.
#[tokio::test]
async fn a_cookie_set_just_under_its_bound_passes_the_body_limit() {
    use rd_api_core::container_upload::MAX_COOKIE_SET_BYTES;
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let row = "example.com\tTRUE\t/\tFALSE\t0\tsession\tvalue\n";
    let cookies = row.repeat((MAX_COOKIE_SET_BYTES - 1) / row.len());
    assert!(
        cookies.len() < MAX_COOKIE_SET_BYTES && cookies.len() > MAX_COOKIE_SET_BYTES - row.len()
    );

    let account = json!({
        "provider": "no-such-provider", "label": "Main", "username": null,
        "credential_mode": null, "secret": null, "cookies": cookies,
        "proxy_profile_id": null, "enabled": true,
    });
    let delivery = json!({ "cookies": cookies });
    let handover = "00000000-0000-7000-8000-000000000001";
    for (uri, bearer, body) in [
        ("/api/v1/accounts".to_owned(), None, account),
        (
            format!("/api/v1/capture/browser-sessions/{handover}"),
            Some(CAPTURE_BEARER),
            delivery,
        ),
    ] {
        let body = body.to_string().into_bytes();
        assert!(
            body.len() > 4 * MIB,
            "{uri}: the escaped set is longer than the set"
        );
        let (status, answer) = send(&router, request("POST", &uri, bearer, JSON, body)).await;
        // No hand-over is waiting under this id: the handler read the body and answers 404
        // with its own code, which only a request past the body limit can get.
        if answer["code"] != "browser_session.not_waiting" {
            assert_read_whole(&uri, status, &answer);
        }
        assert_ne!(answer["code"], "account.cookies_invalid", "{uri}: {answer}");
        assert_ne!(
            answer["code"], "browser_session.cookies_invalid",
            "{uri}: {answer}"
        );
    }
}

/// `capture/batches` takes a batch of the most links, each with the largest request body, and
/// refuses one byte more with its own limit.
#[tokio::test]
async fn a_capture_batch_takes_its_computed_maximum_and_not_a_byte_more() {
    use rd_api_core::container_upload::CAPTURE_BATCH_BODY_LIMIT_BYTES as LIMIT;
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    // No link in it: read whole, then refused for that, and nothing is stored or checked.
    let batch = json!({ "text": "no link here", "source": "browser_extension" });
    let at = |length: usize| {
        let document = batch.to_string().into_bytes();
        padded(&batch, length - document.len())
    };

    let (status, answer) = send(
        &router,
        request(
            "POST",
            "/api/v1/capture/batches",
            Some(CAPTURE_BEARER),
            JSON,
            at(LIMIT),
        ),
    )
    .await;
    assert_read_whole("capture/batches at its limit", status, &answer);
    assert_eq!(answer["code"], "collector.no_links_found", "{answer}");

    let (status, answer) = send(
        &router,
        request(
            "POST",
            "/api/v1/capture/batches",
            Some(CAPTURE_BEARER),
            JSON,
            at(LIMIT + 1),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{answer}");
    assert_eq!(answer["code"], "request.body_too_large", "{answer}");
    assert_eq!(answer["params"]["max_mib"], LIMIT.div_ceil(MIB).to_string());
    assert_eq!(answer["params"]["max_bytes"], LIMIT.to_string());
}
