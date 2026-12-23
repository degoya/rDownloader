//! Which request carries the credential, against real TLS origins: every hop is recorded.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use reqwest::{Client, redirect::Policy};

use super::send;
use crate::{
    query_credential::{
        QueryCredential,
        tests::{KEY_ENCODED, USER_ENCODED, assert_clean, client, credential, failure, url},
    },
    test_support::{
        Log, Reply, TestCa, entries, forget_fixture_port, listen, read_head, tls_service,
    },
};

/// One listener under two names: `127.0.0.1` is the provider, `localhost` a foreign host.
/// `answer` gets the host, the path with its query, and the port.
async fn origin(
    ca: &TestCa,
    answer: impl Fn(&str, &str, u16) -> Reply + Send + Sync + 'static,
) -> (u16, Log) {
    tls_service(ca.server(&["127.0.0.1", "localhost"]), move |head| {
        let path = head.split(' ').nth(1).unwrap_or_default();
        let host = header(head, "host").unwrap_or_default();
        let (name, port) = host.rsplit_once(':').unwrap_or((&host, "0"));
        answer(name, path, port.parse().unwrap_or(0))
    })
    .await
}

fn header(head: &str, name: &str) -> Option<String> {
    head.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name)
            .then(|| value.trim().to_owned())
    })
}

fn moved(location: &str) -> Reply {
    Reply::http("302 Found", &[("location", location)], b"")
}

fn file() -> Reply {
    Reply::http("200 OK", &[], b"file")
}

fn carried() -> String {
    format!("userid={USER_ENCODED}&apikey={KEY_ENCODED}")
}

/// The requests to `host`, as recorded.
fn to(log: &Log, host: &str) -> Vec<String> {
    entries(log)
        .into_iter()
        .filter(|head| header(head, "host").is_some_and(|value| value.starts_with(host)))
        .collect()
}

#[tokio::test]
async fn the_provider_gets_it_and_the_caller_gets_the_address_without_it() {
    let ca = TestCa::new();
    let (port, log) = origin(&ca, |_, _, _| file()).await;
    let bare = url(&format!("https://127.0.0.1:{port}/getfile.php?link=x"));
    let answer = send(Some(&credential()), client(&ca).await.get(bare.clone()))
        .await
        .expect("answer");
    assert_eq!(answer.url, bare);
    let seen = entries(&log);
    assert_eq!(seen.len(), 1);
    assert!(
        seen[0].contains(&format!("?link=x&{} HTTP", carried())),
        "{seen:?}"
    );
}

/// A redirect on the provider's own host that repeats the two parameters: they are sent once,
/// and the address handed back has neither.
#[tokio::test]
async fn a_redirect_on_the_same_host_is_followed_with_it_and_kept_without_it() {
    let ca = TestCa::new();
    let (port, log) = origin(&ca, |_, path, _| {
        if path.starts_with("/getfile.php") {
            moved(&format!("/files/a.bin?t=1&{}", carried()))
        } else {
            file()
        }
    })
    .await;
    let start = url(&format!("https://127.0.0.1:{port}/getfile.php?link=x"));
    let answer = send(Some(&credential()), client(&ca).await.get(start))
        .await
        .expect("answer");
    assert_eq!(
        answer.url,
        url(&format!("https://127.0.0.1:{port}/files/a.bin?t=1"))
    );
    let seen = entries(&log);
    assert_eq!(seen.len(), 2);
    assert!(
        seen[1].starts_with(&format!("GET /files/a.bin?t=1&{} HTTP", carried())),
        "{seen:?}"
    );
    assert_eq!(header(&seen[1], "referer"), None);
}

/// Another host gets the bare address the redirect named, no `Referer` with the address before
/// it, and no `Authorization`; what belongs to the transfer stays.
#[tokio::test]
async fn a_foreign_host_gets_nothing_of_it() {
    let ca = TestCa::new();
    let (port, log) = origin(&ca, |host, _, port| {
        if host == "127.0.0.1" {
            moved(&format!("https://localhost:{port}/cdn/a.bin?sig=abc"))
        } else {
            file()
        }
    })
    .await;
    let request = client(&ca)
        .await
        .get(url(&format!("https://127.0.0.1:{port}/getfile.php?link=x")))
        .header("authorization", "Bearer other")
        .header("range", "bytes=0-0");
    let answer = send(Some(&credential()), request).await.expect("answer");
    assert_eq!(
        answer.url,
        url(&format!("https://localhost:{port}/cdn/a.bin?sig=abc"))
    );
    let foreign = to(&log, "localhost");
    assert_eq!(foreign.len(), 1);
    assert_clean("the request to the foreign host", &foreign[0]);
    assert_eq!(header(&foreign[0], "referer"), None);
    assert_eq!(header(&foreign[0], "authorization"), None);
    assert_eq!(header(&foreign[0], "range").as_deref(), Some("bytes=0-0"));
}

/// The provider's own host in the clear is a foreign one.
#[tokio::test]
async fn a_redirect_to_http_gets_nothing_of_it() {
    let (listener, plain) = listen().await;
    let asked = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let head = read_head(&mut stream).await;
        let Reply::Send(bytes) = file() else {
            unreachable!("a whole answer");
        };
        let _ = tokio::io::AsyncWriteExt::write_all(&mut stream, &bytes).await;
        head
    });
    let ca = TestCa::new();
    // The cookie repeats the credential, and cookies know neither ports nor, unless the server
    // says so, `https`.
    let (port, _) = origin(&ca, move |_, _, _| {
        let target = format!("http://127.0.0.1:{plain}/a.bin");
        let cookie = format!("session={KEY_ENCODED}; Path=/");
        Reply::http(
            "302 Found",
            &[("location", &target), ("set-cookie", &cookie)],
            b"",
        )
    })
    .await;
    let start = url(&format!("https://127.0.0.1:{port}/getfile.php"));
    let answer = send(Some(&credential()), client(&ca).await.get(start))
        .await
        .expect("answer");
    assert_eq!(answer.url, url(&format!("http://127.0.0.1:{plain}/a.bin")));
    let head = asked.await.expect("the plain request");
    assert_clean("the request over http", &head);
    assert_eq!(header(&head, "cookie"), None);
    assert_eq!(header(&head, "referer"), None);
}

/// The provider writes the credential into the address of its file server itself: requested to
/// the letter, with nothing added. The caller gets the provider's own address in its place.
#[tokio::test]
async fn an_address_the_provider_wrote_it_into_is_followed_as_written_and_handed_to_nobody() {
    let targets: [fn(u16) -> String; 6] = [
        |port| format!("https://localhost:{port}/f?{}", carried()),
        |port| format!("https://localhost:{port}/f?token={KEY_ENCODED}"),
        |port| format!("https://localhost:{port}/canary%2Bkey%2F%20%257%262f1c/f"),
        |port| format!("https://localhost:{port}/f?account={USER_ENCODED}"),
        |port| format!("https://localhost:{port}/canary%40user%2041/f"),
        |port| format!("https://127.0.0.1:{port}/f?token={KEY_ENCODED}"),
    ];
    for target in targets {
        let ca = TestCa::new();
        let (port, log) = origin(&ca, move |_, path, port| {
            if path.starts_with("/getfile.php") {
                moved(&target(port))
            } else {
                file()
            }
        })
        .await;
        let start = url(&format!("https://127.0.0.1:{port}/getfile.php?link=x"));
        let credential = credential();
        let answer = send(Some(&credential), client(&ca).await.get(start.clone()))
            .await
            .unwrap_or_else(|error| panic!("{}: {:?}", target(port), failure(error)));
        assert_eq!(answer.url, start);
        assert!(!answer.withheld);
        let written = target(port);
        assert_eq!(answer.from_provider, written.contains("127.0.0.1"));
        assert_clean("the credential's own text", &format!("{credential:?}"));
        let seen = entries(&log);
        assert_eq!(seen.len(), 2, "{seen:?}");
        let (_, path) = written.split_once(&port.to_string()).expect("a path");
        assert!(
            seen[1].starts_with(&format!("GET {path} HTTP")),
            "{path}: {seen:?}"
        );
        assert_eq!(header(&seen[1], "referer"), None);
    }
}

/// The parts of a file go to the file server directly: the provider is asked once. When the
/// address there has run out it is asked again, and another credential knows nothing of it.
#[tokio::test]
async fn a_written_address_is_asked_directly_until_it_runs_out() {
    let ca = TestCa::new();
    let issued = Arc::new(AtomicUsize::new(0));
    let valid = Arc::new(AtomicUsize::new(1));
    let (issuing, accepted) = (Arc::clone(&issued), Arc::clone(&valid));
    let (port, log) = origin(&ca, move |host, path, port| {
        if host == "127.0.0.1" {
            let number = issuing.fetch_add(1, Ordering::SeqCst) + 1;
            return moved(&format!("https://localhost:{port}/{number}?{}", carried()));
        }
        if path.starts_with(&format!("/{}?", accepted.load(Ordering::SeqCst))) {
            file()
        } else {
            Reply::http("403 Forbidden", &[], b"")
        }
    })
    .await;
    let start = url(&format!("https://127.0.0.1:{port}/getfile.php?link=x"));
    let (credential, fresh, client) = (credential(), credential(), client(&ca).await);
    let ask = async |credential: &QueryCredential| {
        let request = client
            .get(start.clone())
            .header("authorization", "Bearer x");
        let answer = send(Some(credential), request).await.expect("answer");
        assert_eq!(answer.url, start);
        assert!(answer.response.status().is_success());
    };
    ask(&credential).await;
    ask(&credential).await;
    ask(&credential.clone()).await;
    assert_eq!(to(&log, "127.0.0.1").len(), 1, "asked once for three parts");
    assert_eq!(to(&log, "localhost").len(), 3);

    valid.store(2, Ordering::SeqCst);
    ask(&credential).await;
    assert_eq!(to(&log, "127.0.0.1").len(), 2, "asked again after the 403");
    for head in to(&log, "localhost") {
        assert_eq!(header(&head, "authorization"), None, "{head}");
    }
    valid.store(3, Ordering::SeqCst);
    ask(&fresh).await;
    assert_eq!(
        to(&log, "127.0.0.1").len(),
        3,
        "another attempt starts anew"
    );
}

/// Refused before the address is asked: the provider's redirect to `http`, and one of a foreign
/// host, wherever it leads and however it came by the credential.
#[tokio::test]
async fn an_address_that_repeats_it_is_not_requested_over_http_nor_for_a_foreign_host() {
    let written = |host: &str, port: u16| format!("https://{host}:{port}/f?{}", carried());
    let routes: [fn(u16) -> String; 3] = [
        |port| format!("http://127.0.0.1:{port}/f?{}", carried()),
        |port| format!("http://localhost:{port}/f?token={KEY_ENCODED}"),
        |port| format!("https://localhost:{port}/away"),
    ];
    for (route, asked) in routes.into_iter().zip([1, 1, 2]) {
        for back in ["localhost", "127.0.0.1"] {
            let ca = TestCa::new();
            let (port, log) = origin(&ca, move |_, path, port| {
                if path == "/away" {
                    moved(&written(back, port))
                } else {
                    moved(&route(port))
                }
            })
            .await;
            let start = url(&format!("https://127.0.0.1:{port}/getfile.php"));
            let refused = send(Some(&credential()), client(&ca).await.get(start))
                .await
                .err()
                .map(failure)
                .unwrap_or_else(|| panic!("{} was followed", route(port)));
            assert_eq!(
                refused.code.as_deref(),
                Some("download.credential_redirect")
            );
            assert_eq!(refused.category, rd_core::FailureKind::Permanent);
            assert_clean("the failure", &format!("{refused:?}"));
            assert_eq!(entries(&log).len(), asked, "{} was asked", route(port));
        }
    }
}

/// A foreign host cannot send the person's credential back to an address of its choosing.
#[tokio::test]
async fn a_foreign_host_that_redirects_back_does_not_bring_it_back() {
    let ca = TestCa::new();
    let (port, log) = origin(&ca, |host, path, port| match (host, path) {
        ("localhost", _) => moved(&format!("https://127.0.0.1:{port}/delete-account")),
        (_, "/delete-account") => file(),
        _ => moved(&format!("https://localhost:{port}/away")),
    })
    .await;
    let start = url(&format!("https://127.0.0.1:{port}/getfile.php"));
    let answer = send(Some(&credential()), client(&ca).await.get(start))
        .await
        .expect("answer");
    assert!(answer.withheld, "the lost trust was not reported");
    let seen = entries(&log);
    assert_eq!(seen.len(), 3);
    assert!(seen[0].contains(&carried()), "{seen:?}");
    for later in &seen[1..] {
        assert_clean("a later hop", later);
    }
}

/// Another service on the provider's own host is a foreign one.
#[tokio::test]
async fn another_port_of_the_host_gets_nothing_of_it() {
    let ca = TestCa::new();
    let (other, beside) = origin(&ca, |_, _, _| file()).await;
    forget_fixture_port(other);
    let (port, _) = origin(&ca, move |_, _, _| {
        moved(&format!("https://127.0.0.1:{other}/a.bin"))
    })
    .await;
    let start = url(&format!("https://127.0.0.1:{port}/getfile.php"));
    let answer = send(Some(&credential()), client(&ca).await.get(start))
        .await
        .expect("answer");
    assert!(answer.withheld);
    let seen = entries(&beside);
    assert_eq!(seen.len(), 1);
    assert_clean("the request to the other port", &seen[0]);
}

/// A captured form sent to a foreign host by such an account is redirected by the library, as
/// it is for any other account.
#[tokio::test]
async fn a_form_to_a_foreign_host_follows_its_redirect() {
    let ca = TestCa::new();
    let (port, log) = origin(&ca, |_, path, _| match path {
        "/form" => moved("/file"),
        _ => file(),
    })
    .await;
    let form = client(&ca)
        .await
        .post(url(&format!("https://localhost:{port}/form")))
        .body("a=b");
    let answer = send(Some(&credential()), form).await.expect("answer");
    assert_eq!(answer.url, url(&format!("https://localhost:{port}/file")));
    assert!(answer.withheld);
    assert_eq!(entries(&log).len(), 2);
}

#[tokio::test]
async fn a_redirect_loop_ends_after_ten_hops() {
    let ca = TestCa::new();
    let (port, log) = origin(&ca, |_, _, _| moved("/again")).await;
    let start = url(&format!("https://127.0.0.1:{port}/again"));
    let refused = send(Some(&credential()), client(&ca).await.get(start))
        .await
        .err()
        .map(failure)
        .expect("a loop has no answer");
    assert_eq!(refused.code.as_deref(), Some("download.network_failed"));
    assert_eq!(entries(&log).len(), 11);
}

/// Nothing listens: the library's error names the whole address, the failure none of it.
#[tokio::test]
async fn a_failed_connection_does_not_name_it() {
    let (listener, port) = listen().await;
    drop(listener);
    let ca = TestCa::new();
    let start = url(&format!("https://127.0.0.1:{port}/getfile.php?link=x"));
    let refused = send(Some(&credential()), client(&ca).await.get(start))
        .await
        .err()
        .map(failure)
        .expect("nothing listens");
    assert_eq!(refused.category, rd_core::FailureKind::Offline);
    let text = format!("{refused:?}");
    assert_clean("the failure", &text);
    assert!(!text.contains("://"), "{text}");
}

/// The error a client's policy ends a redirect with holds the address a second time, inside
/// itself, where removing it from the outer error does not reach.
#[tokio::test]
async fn an_address_inside_a_nested_error_does_not_survive() {
    let ca = TestCa::new();
    let (port, _) = origin(&ca, |_, _, _| moved("/next")).await;
    let refusing = Client::builder()
        .no_proxy()
        .add_root_certificate(reqwest::Certificate::from_pem(ca.pem.as_bytes()).expect("ca"))
        .redirect(Policy::custom(|attempt| attempt.error("refused by policy")))
        .build()
        .expect("client");
    let start = url(&format!("https://127.0.0.1:{port}/getfile.php"));
    let refused = send(Some(&credential()), refusing.get(start))
        .await
        .err()
        .map(failure)
        .expect("the policy refuses");
    let text = format!("{refused:?}");
    assert_clean("the failure", &text);
    assert!(!text.contains("://"), "{text}");
}
