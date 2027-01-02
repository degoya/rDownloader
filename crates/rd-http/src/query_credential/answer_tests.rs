//! The provider's JSON answers in place of the file, through the probe and the engine: which
//! failure they become, and that none of their bytes reaches the part file.

use std::{path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use rd_core::{ChunkId, Failure, FailureKind};
use rd_limits::ScopedLimiter;
use tokio_util::sync::CancellationToken;

use crate::{
    CheckpointSink, ChunkSpec, DownloadEngine, DownloadOutcome, DownloadRequest, HttpDownloadError,
    probe_with_credential,
    query_credential::tests::{assert_clean, client, credential, failure, url},
    test_support::{Reply, TestCa, entries, tls_service},
};

const JSON: (&str, &str) = ("content-type", "application/json; charset=utf-8");
const FILE: (&str, &str) = ("content-type", "application/octet-stream");

struct Ignored;

#[async_trait]
impl CheckpointSink for Ignored {
    async fn commit(&self, _chunk: ChunkId, _offset: u64) -> anyhow::Result<()> {
        Ok(())
    }
}

/// Fetches `length` bytes from `committed` on into `part`, from a provider that gives `answer`.
/// Far past what an answer takes on a busy machine, where 500 ms once were not enough.
const PATIENT: Duration = Duration::from_secs(30);

async fn fetch(
    part: &Path,
    length: u64,
    committed: u64,
    answer: impl Fn(&str) -> Reply + Send + Sync + 'static,
) -> Result<DownloadOutcome, HttpDownloadError> {
    fetch_within(PATIENT, part, length, committed, answer).await
}

/// [`fetch`] that gives up after `stall` without a byte, for the server that stays silent.
async fn fetch_within(
    stall: Duration,
    part: &Path,
    length: u64,
    committed: u64,
    answer: impl Fn(&str) -> Reply + Send + Sync + 'static,
) -> Result<DownloadOutcome, HttpDownloadError> {
    let ca = TestCa::new();
    let (port, _) = tls_service(ca.server(&["127.0.0.1", "localhost"]), answer).await;
    let mut request = DownloadRequest::get(
        url(&format!("https://127.0.0.1:{port}/getfile.php?link=x")),
        part.to_path_buf(),
        Some(length),
        vec![ChunkSpec {
            id: ChunkId::new(),
            start: 0,
            end: Some(length),
            committed,
        }],
    );
    request.use_ranges = committed > 0;
    request.etag = (committed > 0).then(|| "\"v1\"".to_owned());
    DownloadEngine::new(client(&ca).await, ScopedLimiter::unlimited())
        .with_stall_timeout(stall)
        .with_query_credential(Some(Arc::new(credential())))
        .download(request, Arc::new(Ignored), CancellationToken::new())
        .await
}

async fn probed(answer: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Option<Failure> {
    let ca = TestCa::new();
    let (port, _) = tls_service(ca.server(&["127.0.0.1", "localhost"]), answer).await;
    probe_with_credential(
        &client(&ca).await,
        url(&format!("https://127.0.0.1:{port}/getfile.php?link=x")),
        &[],
        Some(&credential()),
    )
    .await
    .err()
    .map(failure)
}

/// The documented numbers, under status 200 as the service sends them. The queue acts on the
/// ends of three of the codes, so those are asked as the queue asks them.
#[tokio::test]
async fn a_documented_number_becomes_its_failure() {
    let limited = |seconds| FailureKind::RateLimited {
        retry_after_seconds: Some(seconds),
    };
    let cases = [
        ("400", FailureKind::Permanent, "refused"),
        ("401", FailureKind::AccountInvalid, "credentials_refused"),
        ("402", FailureKind::Unsupported, "host_unsupported"),
        ("403", limited(3600), "traffic_exhausted"),
        ("404", FailureKind::Offline, "file_offline"),
        ("429", limited(60), "too_many_connections"),
        (
            "500",
            FailureKind::Transient {
                retry_after_seconds: Some(300),
            },
            "host_unavailable",
        ),
        ("418", FailureKind::Permanent, "refused"),
        ("\"404\"", FailureKind::Offline, "file_offline"),
    ];
    for (number, kind, code) in cases {
        // The message is foreign and repeats the request; nothing of it may come through.
        let body = format!(
            r#"{{"code":{number},"message":"refused userid=canary@user 41 canary+key/ %7&2f1c"}}"#
        );
        let answer = move |_: &str| Reply::http("200 OK", &[JSON], body.as_bytes());
        let failed = probed(answer).await.expect("a refusal is no file");
        assert_eq!(failed.category, kind, "{number}");
        assert_eq!(
            failed.code.as_deref(),
            Some(format!("download.provider.{code}").as_str()),
            "{number}"
        );
        assert_eq!(failed.params["code"], number.trim_matches('"'));
        assert_clean("the failure", &format!("{failed:?}"));

        assert_eq!(
            rd_core::is_account_traffic_exhausted(&failed),
            number == "403",
            "{number}"
        );
        assert_eq!(
            rd_core::is_host_hold(&failed),
            matches!(number, "402" | "500"),
            "{number}"
        );
        assert_eq!(rd_core::is_host_unsupported(&failed), number == "402");
    }
}

/// Status, type and number may disagree: a documented number wins, else the error status.
#[tokio::test]
async fn an_error_status_keeps_its_kind_unless_the_number_says_more() {
    let forbidden =
        |body: &'static str| move |_: &str| Reply::http("403 Forbidden", &[JSON], body.as_bytes());
    let known = probed(forbidden(r#"{"code":403,"message":"m"}"#)).await;
    assert_eq!(
        known.expect("refused").code.as_deref(),
        Some("download.provider.traffic_exhausted")
    );
    for body in [r#"{"code":7}"#, "[]", "broken"] {
        let plain = probed(forbidden(body)).await.expect("refused");
        assert_eq!(
            plain.code.as_deref(),
            Some("download.http_status"),
            "{body}"
        );
    }
    let waits = probed(|_| {
        Reply::http(
            "200 OK",
            &[JSON, ("retry-after", "42")],
            br#"{"code":429,"message":"m"}"#,
        )
    })
    .await
    .expect("refused");
    assert_eq!(
        waits.category,
        FailureKind::RateLimited {
            retry_after_seconds: Some(42)
        }
    );
}

/// The bytes there already, the status and the headers of one answer.
type Case = (u64, &'static str, Vec<(&'static str, String)>);

/// JSON never reaches the part file: not as a fresh file, not as the rest of a resumed one,
/// not under a `206` that names the right range, and not when nobody declares it.
#[tokio::test]
async fn no_byte_of_a_refusal_is_written() {
    const BODY: &[u8] = br#"{"code":402,"message":"no"}"#;
    let length = BODY.len() as u64;
    let half = "0123456789";
    let ranged = format!("bytes 10-{}/{length}", length - 1);
    let as_file: Vec<Case> = vec![
        (0, "200 OK", vec![(JSON.0, JSON.1.to_owned())]),
        (0, "200 OK", vec![]),
        (0, "200 OK", vec![(FILE.0, FILE.1.to_owned())]),
        (0, "200 OK", vec![("content-type", "text/plain".to_owned())]),
        (10, "200 OK", vec![(JSON.0, JSON.1.to_owned())]),
        (10, "200 OK", vec![]),
        (
            10,
            "206 Partial Content",
            vec![
                (JSON.0, JSON.1.to_owned()),
                ("content-range", ranged.clone()),
            ],
        ),
        (
            10,
            "206 Partial Content",
            vec![(FILE.0, FILE.1.to_owned()), ("content-range", ranged)],
        ),
    ];
    for (committed, status, headers) in as_file {
        let directory = tempfile::tempdir().expect("temporary directory");
        let part = directory.path().join("file.part");
        let before = if committed > 0 { half } else { "" };
        std::fs::write(&part, before).expect("part");
        let label = format!("{committed} {status} {headers:?}");
        let answer = move |_: &str| {
            let headers: Vec<(&str, &str)> = headers
                .iter()
                .map(|(name, value)| (*name, value.as_str()))
                .collect();
            Reply::http(status, &headers, BODY)
        };
        let failed = failure(
            fetch(&part, length, committed, answer)
                .await
                .expect_err("a refusal is no file"),
        );
        assert_eq!(
            failed.code.as_deref(),
            Some("download.provider.host_unsupported"),
            "{label}"
        );
        let written = std::fs::read(&part).expect("part");
        assert!(
            written.starts_with(before.as_bytes())
                && !written.windows(6).any(|window| window == &BODY[..6]),
            "{label}: {:?}",
            String::from_utf8_lossy(&written)
        );
    }
}

/// A file that merely begins like an object arrives whole, short or long: what was read to look
/// at it is written first.
#[tokio::test]
async fn a_file_that_only_looks_like_json_arrives_whole() {
    let mut long = b"{ \"code\": 402, ".to_vec();
    long.resize(80 * 1024, b'x');
    for body in [
        b"{not json".to_vec(),
        b"[section]\nkey=value\n".to_vec(),
        br#"{"title":"a file"} and more"#.to_vec(),
        b"\xef\xbb\xbf  \n".to_vec(),
        long,
    ] {
        let directory = tempfile::tempdir().expect("temporary directory");
        let part = directory.path().join("file.part");
        let served = body.clone();
        let outcome = fetch(&part, body.len() as u64, 0, move |_| {
            Reply::http("200 OK", &[FILE], &served)
        })
        .await
        .expect("a file");
        assert_eq!(outcome, DownloadOutcome::Complete);
        assert_eq!(std::fs::read(&part).expect("part"), body);
    }
}

/// Whatever the object or the array says and whatever its type: a whole one is a refusal, and
/// its number counts when it is one.
#[tokio::test]
async fn any_whole_json_from_the_provider_is_a_refusal() {
    let cases: [(&'static [u8], &str); 7] = [
        (br#"{"title":"a file","code":1}"#, "refused"),
        (
            br#"{"code":"402 is not the point","message":"m"}"#,
            "refused",
        ),
        (br#"{"error":"no such link"}"#, "refused"),
        (br#"{"code":404}"#, "file_offline"),
        (b"\xef\xbb\xbf\n[1, 2]\n", "refused"),
        (b"{}", "refused"),
        (b"[]", "refused"),
    ];
    for (body, code) in cases {
        for kind in [FILE, ("content-type", "video/x-matroska")] {
            let directory = tempfile::tempdir().expect("temporary directory");
            let part = directory.path().join("file.part");
            let refused = fetch(&part, body.len() as u64, 0, move |_| {
                Reply::http("200 OK", &[kind], body)
            })
            .await
            .expect_err("JSON is no file");
            assert_eq!(
                failure(refused).code,
                Some(format!("download.provider.{code}")),
                "{}",
                String::from_utf8_lossy(body)
            );
            let written = std::fs::read(&part).expect("part");
            assert!(!holds(&written, body), "written: {written:?}");
        }
    }
}

fn holds(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|window| window == needle)
}

/// The provider's host answers over `http`, where a redirect of its own led: nothing went there
/// that identifies the account, and its JSON is a refusal all the same.
#[tokio::test]
async fn json_from_the_providers_host_over_http_is_a_refusal() {
    const BODY: &str = r#"{"code":402,"message":"no"}"#;
    let plain = rd_testkit::serve(
        axum::Router::new().route("/refused", axum::routing::get(|| async { BODY })),
    )
    .await;
    let target = format!("http://127.0.0.1:{}/refused", plain.addr().port());
    let away = target.clone();
    let refused = probed(move |_| Reply::http("302 Found", &[("location", &away)], b"")).await;
    let code = refused.and_then(|failure| failure.code);
    assert_eq!(code.as_deref(), Some("download.provider.host_unsupported"));

    let directory = tempfile::tempdir().expect("temporary directory");
    let part = directory.path().join("file.part");
    let refused = fetch(&part, BODY.len() as u64, 0, move |_| {
        Reply::http("302 Found", &[("location", &target)], b"")
    })
    .await
    .expect_err("JSON is no file");
    assert_eq!(
        failure(refused).code.as_deref(),
        Some("download.provider.host_unsupported")
    );
    assert!(!holds(
        &std::fs::read(&part).expect("part"),
        BODY.as_bytes()
    ));
}

/// Which `.json` file loses: the one the provider sends from its own host, attachment or not.
/// The one it redirects to arrives.
#[tokio::test]
async fn a_json_file_arrives_from_the_file_server_and_not_from_the_provider() {
    const BODY: &[u8] = br#"{"name":"package","version":"1.0.0"}"#;
    let directory = tempfile::tempdir().expect("temporary directory");
    let part = directory.path().join("package.json.part");
    let attachment = ("content-disposition", "attachment; filename=package.json");
    let refused = fetch(&part, BODY.len() as u64, 0, move |_| {
        Reply::http("200 OK", &[JSON, attachment], BODY)
    })
    .await
    .expect_err("declared JSON from the provider");
    assert_eq!(
        failure(refused).code.as_deref(),
        Some("download.provider.refused")
    );

    let outcome = fetch(&part, BODY.len() as u64, 0, |head| {
        let host = head
            .lines()
            .find_map(|line| line.strip_prefix("host: "))
            .unwrap_or_default();
        if let Some(port) = host.strip_prefix("127.0.0.1:") {
            let away = format!("https://localhost:{port}/package.json");
            Reply::http("302 Found", &[("location", &away)], b"")
        } else {
            Reply::http("200 OK", &[JSON], BODY)
        }
    })
    .await
    .expect("the file server's JSON is a file");
    assert_eq!(outcome, DownloadOutcome::Complete);
    assert_eq!(std::fs::read(&part).expect("part"), BODY);
}

/// The answer is read to a bound, so an endless one cannot fill the memory; without its number
/// it is a plain refusal.
#[tokio::test]
async fn an_oversized_answer_is_a_plain_refusal() {
    let mut body = br#"{"message":""#.to_vec();
    body.resize(300 * 1024, b'x');
    body.extend_from_slice(br#"","code":404}"#);
    let refused = probed(move |_| Reply::http("200 OK", &[JSON], &body))
        .await
        .expect("refused");
    assert_eq!(refused.code.as_deref(), Some("download.provider.refused"));
    assert_eq!(refused.params["code"], "200");
}

/// The provider says nothing at all, then a truncated answer: neither names the address.
#[tokio::test]
async fn a_silent_or_broken_answer_does_not_name_it() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let part = directory.path().join("file.part");
    let silent = failure(
        fetch_within(Duration::from_millis(500), &part, 10, 0, |_| {
            Reply::Stall(Vec::new())
        })
        .await
        .expect_err("no answer"),
    );
    assert_eq!(silent.code.as_deref(), Some("download.network_failed"));
    assert_clean("the timeout", &format!("{silent:?}"));

    let broken = failure(
        fetch(&part, 10, 0, |_| {
            Reply::Send(b"HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\n01234".to_vec())
        })
        .await
        .expect_err("half a body"),
    );
    assert_clean("the broken body", &format!("{broken:?}"));
}

/// The probe is sent to a foreign host and from there back to an address of the provider's. The
/// probe asks that address without the credential, and so does the transfer that starts at it.
#[tokio::test]
async fn an_address_a_foreign_host_chose_gets_it_neither_from_the_probe_nor_from_the_transfer() {
    const BODY: &[u8] = b"the file itself";
    let ca = TestCa::new();
    let (port, seen) = tls_service(ca.server(&["127.0.0.1", "localhost"]), |head| {
        let port = head
            .lines()
            .find_map(|line| line.strip_prefix("host: "))
            .and_then(|host| host.rsplit_once(':'))
            .map_or("0", |(_, port)| port);
        let moved =
            |target: String| Reply::http("302 Found", &[("location", target.as_str())], b"");
        match head.split(' ').nth(1).unwrap_or_default() {
            "/chosen" => Reply::file(head, BODY),
            "/away" => moved(format!("https://127.0.0.1:{port}/chosen")),
            _ => moved(format!("https://localhost:{port}/away")),
        }
    })
    .await;
    let client = client(&ca).await;
    let credential = Arc::new(credential());
    // The provider's own address first, then one that was a foreign host's from the start.
    for start in ["127.0.0.1", "localhost"] {
        let path = if start == "localhost" { "away" } else { "get" };
        let start = url(&format!("https://{start}:{port}/{path}"));
        let probe = probe_with_credential(&client, start, &[], Some(&credential))
            .await
            .expect("probe");
        assert_eq!(
            probe.final_url,
            url(&format!("https://127.0.0.1:{port}/chosen"))
        );
        assert!(probe.credential_withheld);

        let directory = tempfile::tempdir().expect("temporary directory");
        let part = directory.path().join("file.part");
        let length = BODY.len() as u64;
        let chunk = ChunkSpec {
            id: ChunkId::new(),
            start: 0,
            end: Some(length),
            committed: 0,
        };
        let query = credential.after(&probe);
        let request =
            DownloadRequest::get(probe.final_url, part.clone(), Some(length), vec![chunk]);
        DownloadEngine::new(client.clone(), ScopedLimiter::unlimited())
            .with_query_credential(Some(query))
            .download(request, Arc::new(Ignored), CancellationToken::new())
            .await
            .expect("transfer");
        assert_eq!(std::fs::read(&part).expect("part"), BODY);
    }
    let heads = entries(&seen);
    assert!(
        heads.iter().any(|head| head.starts_with("GET /chosen")),
        "{heads:?}"
    );
    for head in heads.iter().filter(|head| !head.contains(" /get")) {
        assert_clean("a request to an address a foreign host chose", head);
    }
}
