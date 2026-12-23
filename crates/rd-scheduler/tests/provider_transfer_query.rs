//! RD-1630-08 — a provider whose row declares `transfer_auth = "query"` downloads with its
//! account's credential in the address, and that address exists on the wire only.
//!
//! Run through the real scheduler, a resolver that answers as such a plugin does, a real TLS
//! listener and a real vault: the address passes the probe, the plan, the row a download is
//! resumed from, the engine and every failure text, and any of them could keep it. One
//! listener serves two host names, `127.0.0.1` as the provider and `localhost` as a foreign
//! host. Every case ends with a search of all that was logged and written.

mod common;
#[path = "provider_transfer_query/provider.rs"]
mod provider;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use provider::{Fixture, KEY, USER, carried, holds};
use rd_core::{DownloadState, FailureKind};
use rd_http::test_support::Reply;

const PAYLOAD: &[u8] = b"the first half of it, and the second half";
const HALF: usize = 20;
const NAME: &str = "Film.2026.mkv";

fn moved(location: &str) -> Reply {
    Reply::http("302 Found", &[("location", location)], b"")
}

fn refusal(code: u16) -> Reply {
    // As a careless service might: the message repeats the request.
    let body = format!(
        r#"{{"code":{code},"message":"refused {USER} {KEY} {}"}}"#,
        carried()
    );
    Reply::http(
        "200 OK",
        &[("content-type", "application/json")],
        body.as_bytes(),
    )
}

/// All requests to the provider carried the credential exactly once, and there were some.
fn assert_carried(fixture: &Fixture) {
    let asked = fixture.requests_to("127.0.0.1");
    assert!(!asked.is_empty(), "the provider was never asked");
    for head in asked {
        let line = head.lines().next().unwrap_or_default();
        assert_eq!(line.matches(&carried()).count(), 1, "{line}");
        assert_eq!(line.matches("userid").count(), 1, "{line}");
    }
}

/// The probe and every chunk of a file large enough for several.
#[tokio::test]
async fn every_request_to_the_provider_carries_it_and_nothing_keeps_it() {
    let payload: Vec<u8> = (0..9 * 1024 * 1024_usize)
        .map(|at| u8::try_from((at + at / 251) % 255).expect("a byte"))
        .collect();
    let served = payload.clone();
    let fixture = Fixture::new(move |asked| Reply::file(asked.head, &served)).await;
    let id = fixture.enqueue("file/abc", NAME).await;
    fixture.completed(id).await;

    assert!(fixture.finished(NAME) == payload, "the file differs");
    assert_carried(&fixture);
    assert!(
        fixture.requests_to("127.0.0.1").len() >= 3,
        "a probe and several chunks"
    );
    fixture.assert_nowhere(id).await;
}

/// A link on the provider's host that no plugin took goes out as it stands, though its download
/// has the account: the probe, a transfer that breaks off and the resumed one. An error answer
/// of the provider's is still none of the file.
#[tokio::test]
async fn a_link_no_plugin_resolved_never_gets_it() {
    let breaks = Arc::new(AtomicBool::new(true));
    let breaking = Arc::clone(&breaks);
    let fixture = Fixture::new(move |asked| {
        if asked.path.starts_with("/refused") {
            return refusal(404);
        }
        match Reply::file(asked.head, PAYLOAD) {
            Reply::Send(mut bytes)
                if asked.head.starts_with("GET ") && breaking.load(Ordering::SeqCst) =>
            {
                bytes.truncate(bytes.len() - 5);
                Reply::Send(bytes)
            }
            other => other,
        }
    })
    .await;
    let id = fixture.enqueue_unresolved("files/release.bin", NAME).await;
    fixture.failed(id).await;
    breaks.store(false, Ordering::SeqCst);
    fixture.scheduler.resume(id).await.expect("resume");
    fixture.completed(id).await;
    assert_eq!(fixture.finished(NAME), PAYLOAD);

    let refused = fixture.enqueue_unresolved("refused", "refused.bin").await;
    let failure = fixture.failed(refused).await;
    assert_eq!(
        failure.code.as_deref(),
        Some("download.provider.file_offline")
    );

    let asked = fixture.requests_to("127.0.0.1");
    assert!(asked.len() >= 4, "{asked:?}");
    for head in asked {
        for secret in ["userid", "apikey", "canary"] {
            assert!(!head.contains(secret), "{secret} was sent there: {head}");
        }
    }
    fixture.assert_nowhere(id).await;
}

/// The provider sends the bytes from a file server of somebody else's. The probe's hop and the
/// chunks, which go there directly, carry nothing; nor does a `Referer` name where they came
/// from. The address on the way repeats the parameters on the provider's own host first.
#[tokio::test]
async fn a_redirect_to_another_host_takes_nothing_along() {
    let fixture = Fixture::new(|asked| {
        if !asked.at_provider() {
            Reply::file(asked.head, PAYLOAD)
        } else if asked.path.starts_with("/api/2/getfile.php") {
            let node = format!("/node/7?{}", carried());
            let cookie = format!("session={}; Path=/", carried());
            Reply::http(
                "302 Found",
                &[("location", &node), ("set-cookie", &cookie)],
                b"",
            )
        } else {
            moved(&format!("https://localhost:{}/dl/1f3c.bin", asked.port))
        }
    })
    .await;
    let id = fixture.enqueue("file/abc", NAME).await;
    fixture.completed(id).await;

    assert_eq!(fixture.finished(NAME), PAYLOAD);
    assert_carried(&fixture);
    for head in fixture.requests_to("127.0.0.1") {
        assert!(!head.contains("cookie"), "a cookie went along: {head}");
    }
    let foreign = fixture.requests_to("localhost");
    assert!(
        foreign.len() >= 2,
        "the probe and the transfer: {foreign:?}"
    );
    for head in foreign {
        for secret in ["userid", "apikey", "canary", "referer"] {
            assert!(!head.contains(secret), "{secret} went abroad: {head}");
        }
    }
    fixture.assert_nowhere(id).await;
}

/// The foreign host sends the probe back to an address of the provider's that it chose. Neither
/// the probe nor the chunks, which start at that address, take the credential there; nor does
/// a resumed or repeated attempt, which begins with the provider's own address again.
#[tokio::test]
async fn an_address_the_other_host_chose_never_gets_it() {
    let breaks = Arc::new(AtomicBool::new(true));
    let breaking = Arc::clone(&breaks);
    let fixture = Fixture::new(move |asked| {
        if !asked.at_provider() {
            return moved(&format!("https://127.0.0.1:{}/chosen", asked.port));
        }
        if asked.path.starts_with("/api/2/getfile.php") {
            return moved(&format!("https://localhost:{}/away", asked.port));
        }
        match Reply::file(asked.head, PAYLOAD) {
            Reply::Send(mut bytes)
                if asked.head.starts_with("GET ") && breaking.load(Ordering::SeqCst) =>
            {
                bytes.truncate(bytes.len() - 5);
                Reply::Send(bytes)
            }
            other => other,
        }
    })
    .await;
    let id = fixture.enqueue("file/abc", NAME).await;
    fixture.failed(id).await;
    breaks.store(false, Ordering::SeqCst);
    fixture.scheduler.resume(id).await.expect("resume");
    fixture.completed(id).await;
    assert_eq!(fixture.finished(NAME), PAYLOAD);

    let (chosen, own): (Vec<String>, Vec<String>) = fixture
        .requests_to("127.0.0.1")
        .into_iter()
        .partition(|head| head.contains(" /chosen"));
    assert!(own.iter().all(|head| head.contains(&carried())), "{own:?}");
    assert!(
        chosen
            .iter()
            .filter(|head| head.starts_with("GET "))
            .count()
            >= 2,
        "both transfers: {chosen:?}"
    );
    for head in chosen {
        for secret in ["userid", "apikey", "canary"] {
            assert!(!head.contains(secret), "{secret} was sent there: {head}");
        }
    }
    fixture.assert_nowhere(id).await;
}

/// What Premium.to is reported to do: the redirect to the account's file server has the
/// credential in it, written there by the provider. The probe and every chunk get the file from
/// that address as it stands, the provider is asked for it only while probing, and nothing keeps
/// it, neither after a transfer that broke off nor after the one that ended.
#[tokio::test]
async fn a_redirect_the_provider_wrote_it_into_loads_the_file_and_nothing_keeps_it() {
    let payload: Vec<u8> = (0..9 * 1024 * 1024_usize)
        .map(|at| u8::try_from((at + at / 251) % 255).expect("a byte"))
        .collect();
    let served = payload.clone();
    let breaks = Arc::new(AtomicBool::new(true));
    let breaking = Arc::clone(&breaks);
    let written = || format!("/dl/1f3c.bin?{}&link=x", carried());
    let fixture = Fixture::new(move |asked| {
        if asked.at_provider() {
            return moved(&format!("https://localhost:{}{}", asked.port, written()));
        }
        match Reply::file(asked.head, &served) {
            Reply::Send(mut bytes) if bytes.len() > 4096 && breaking.load(Ordering::SeqCst) => {
                bytes.truncate(bytes.len() - 5);
                Reply::Send(bytes)
            }
            other => other,
        }
    })
    .await;
    let id = fixture.enqueue("file/abc", NAME).await;
    fixture.failed(id).await;
    fixture.assert_nowhere(id).await;

    breaks.store(false, Ordering::SeqCst);
    fixture.scheduler.resume(id).await.expect("resume");
    fixture.completed(id).await;
    assert!(fixture.finished(NAME) == payload, "the file differs");
    assert_carried(&fixture);
    let foreign = fixture.requests_to("localhost");
    let own = fixture.requests_to("127.0.0.1");
    assert!(
        foreign.len() > own.len(),
        "{} of {}",
        own.len(),
        foreign.len()
    );
    assert!(own.len() <= 4, "asked for each chunk: {own:?}");
    for head in foreign {
        let line = head.lines().next().unwrap_or_default();
        assert!(line.contains(&format!(" {} ", written())), "{line}");
        assert!(!head.contains("referer"), "{head}");
    }
    fixture.assert_nowhere(id).await;
}

/// A redirect that takes the credential along over `http`, or that a foreign host wrote it
/// into: refused, the address is never asked, and nothing quotes it.
#[tokio::test]
async fn a_redirect_that_may_not_name_it_ends_the_download() {
    for by_provider in [true, false] {
        let fixture = Fixture::new(move |asked| {
            let port = asked.port;
            if by_provider {
                moved(&format!("http://127.0.0.1:{port}/dl?{}", carried()))
            } else if asked.at_provider() {
                moved(&format!("https://localhost:{port}/away"))
            } else {
                moved(&format!("https://localhost:{port}/dl?{}", carried()))
            }
        })
        .await;
        let id = fixture.enqueue("file/abc", NAME).await;
        let failure = fixture.failed(id).await;
        assert_eq!(
            failure.code.as_deref(),
            Some("download.credential_redirect")
        );
        for host in ["127.0.0.1", "localhost"] {
            let asked = fixture.requests_to(host);
            assert!(asked.iter().all(|head| !head.contains(" /dl")), "{asked:?}");
        }
        fixture.assert_nowhere(id).await;
    }
}

/// Paused halfway and resumed, then answered with a refusal, then resumed again: each start
/// asks with the credential for the rest, and the refusal leaves the kept half as it was.
#[tokio::test]
async fn a_resumed_transfer_carries_it_and_a_refusal_halfway_is_not_written() {
    let (stalls, refuses) = (
        Arc::new(AtomicBool::new(true)),
        Arc::new(AtomicBool::new(false)),
    );
    let (stalling, refusing) = (Arc::clone(&stalls), Arc::clone(&refuses));
    let fixture = Fixture::new(move |asked| {
        if refusing.load(Ordering::SeqCst) {
            return refusal(402);
        }
        let answer = Reply::file(asked.head, PAYLOAD);
        match answer {
            Reply::Send(mut bytes)
                if asked.head.starts_with("GET ") && stalling.load(Ordering::SeqCst) =>
            {
                bytes.truncate(bytes.len() - (PAYLOAD.len() - HALF));
                Reply::Stall(bytes)
            }
            other => other,
        }
    })
    .await;
    let id = fixture.enqueue("file/abc", NAME).await;
    let written = |fixture: &Fixture| {
        fixture.on_disk().iter().any(|(path, bytes)| {
            path.extension().is_some_and(|kind| kind == "part") && holds(bytes, &PAYLOAD[..HALF])
        })
    };
    fixture
        .until(id, "written halfway", |_| written(&fixture))
        .await;
    fixture.scheduler.pause(id).await.expect("pause");
    let paused = fixture
        .until(id, "paused", |row| row.state == DownloadState::Paused)
        .await;
    assert_eq!(paused.committed_bytes.get(), HALF as u64);
    fixture.assert_nowhere(id).await;

    stalls.store(false, Ordering::SeqCst);
    refuses.store(true, Ordering::SeqCst);
    fixture.scheduler.resume(id).await.expect("resume");
    let failure = fixture.failed(id).await;
    assert_eq!(
        failure.code.as_deref(),
        Some("download.provider.host_unsupported")
    );
    assert!(written(&fixture), "the kept half is gone");
    assert!(
        !fixture.on_disk().iter().any(|(path, bytes)| path
            .extension()
            .is_some_and(|kind| kind == "part")
            && holds(bytes, b"message")),
        "the refusal was written"
    );
    fixture.assert_nowhere(id).await;
    assert_carried(&fixture);
}

/// A transfer that broke off starts again with the credential and runs to its end.
#[tokio::test]
async fn a_retry_carries_it_again() {
    let breaks = Arc::new(AtomicBool::new(true));
    let breaking = Arc::clone(&breaks);
    let fixture = Fixture::new(move |asked| {
        let answer = Reply::file(asked.head, PAYLOAD);
        match answer {
            Reply::Send(mut bytes)
                if asked.head.starts_with("GET ") && breaking.load(Ordering::SeqCst) =>
            {
                bytes.truncate(bytes.len() - 5);
                Reply::Send(bytes)
            }
            other => other,
        }
    })
    .await;
    let id = fixture.enqueue("file/abc", NAME).await;
    fixture.failed(id).await;
    fixture.assert_nowhere(id).await;

    breaks.store(false, Ordering::SeqCst);
    let before = fixture.requests_to("127.0.0.1").len();
    fixture.scheduler.resume(id).await.expect("resume");
    fixture.completed(id).await;
    assert_eq!(fixture.finished(NAME), PAYLOAD);
    assert!(fixture.requests_to("127.0.0.1").len() > before);
    assert_carried(&fixture);
    fixture.assert_nowhere(id).await;
}

/// What the queue makes of the refusals: the code, the kind, no file, and no foreign text.
#[tokio::test]
async fn a_refusal_ends_the_download_without_a_file_and_without_its_text() {
    let limited = FailureKind::RateLimited {
        retry_after_seconds: Some(3600),
    };
    for (number, kind, code) in [
        (401, FailureKind::AccountInvalid, "credentials_refused"),
        (403, limited, "traffic_exhausted"),
        (404, FailureKind::Offline, "file_offline"),
    ] {
        let fixture = Fixture::new(move |_| refusal(number)).await;
        let id = fixture.enqueue("file/abc", NAME).await;
        let failure = fixture.failed(id).await;
        assert_eq!(
            failure.code.as_deref(),
            Some(format!("download.provider.{code}").as_str())
        );
        assert_eq!(failure.category, kind, "{number}");
        assert!(
            !fixture
                .on_disk()
                .iter()
                .any(|(path, _)| path.ends_with(NAME)),
            "{number} left a file"
        );
        assert_carried(&fixture);
        fixture.assert_nowhere(id).await;
    }
}

/// The address ends in `getfile.php` for every file. Without a `Content-Disposition` the file
/// keeps the name its row got from the original link, sent directly or after a redirect.
#[tokio::test]
async fn a_file_keeps_the_name_of_its_link_and_not_of_the_providers_address() {
    for redirects in [false, true] {
        let fixture = Fixture::new(move |asked| {
            if redirects && asked.at_provider() {
                moved(&format!("https://localhost:{}/dl/1f3c.bin", asked.port))
            } else {
                Reply::file(asked.head, PAYLOAD)
            }
        })
        .await;
        let id = fixture.enqueue(&format!("file/{NAME}"), NAME).await;
        let done = fixture.completed(id).await;
        assert_eq!(done.file_name, NAME, "redirects: {redirects}");
        assert_eq!(fixture.finished(NAME), PAYLOAD);
    }
}

/// A link without a name in it: the row waits under the fallback, and takes the name the server
/// declares, directly or behind a redirect. Without one it keeps the fallback, and never the
/// name of the script.
#[tokio::test]
async fn a_file_without_a_name_takes_the_declared_one_and_never_the_scripts() {
    for (redirects, declares) in [(false, true), (true, true), (false, false), (true, false)] {
        let fixture = Fixture::new(move |asked| {
            if redirects && asked.at_provider() {
                return moved(&format!("https://localhost:{}/dl/1f3c.bin", asked.port));
            }
            let declared = format!("attachment; filename=\"{NAME}\"");
            let mut headers = vec![("content-type", "application/octet-stream")];
            if declares {
                headers.push(("content-disposition", &declared));
            }
            Reply::http("200 OK", &headers, PAYLOAD)
        })
        .await;
        let id = fixture
            .enqueue("file/abc", rd_files::FALLBACK_FILE_NAME)
            .await;
        let done = fixture.completed(id).await;
        let expected = if declares {
            NAME
        } else {
            rd_files::FALLBACK_FILE_NAME
        };
        assert_eq!(
            done.file_name, expected,
            "redirects: {redirects}, declares: {declares}"
        );
    }
}
