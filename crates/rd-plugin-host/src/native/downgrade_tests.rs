//! A plugin's request that carries a credential over `https` takes no redirect to `http`
//! (RD-1630-08): the hop is refused before it is requested, on the same host as well. One that
//! carries none, and one whose own address is `http`, are redirected as before.

use std::sync::Arc;

use rd_http::{
    ClientContext, ClientKey, ClientPool,
    test_support::{Reply, TestCa, tls_service},
};
use reqwest::cookie::Jar;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

use super::{
    DEFAULT_RESPONSE_BYTES, EXCHANGE_TIMEOUT, Limits, SEND_TIMEOUT, exchange, validate_redirect,
};

const LIMITS: Limits = Limits {
    head: SEND_TIMEOUT,
    whole: EXCHANGE_TIMEOUT,
};

fn url(text: &str) -> Url {
    text.parse().expect("url")
}

/// The pooled client a plugin's request goes out on; only its redirect policy asks the gate.
async fn client(ca: &TestCa) -> reqwest::Client {
    ClientPool::default()
        .get_or_create(ClientContext {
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
            custom_ca_pem: vec![ca.pem.clone().into_bytes()],
            auth: None,
            replay_scope: None,
        })
        .await
        .expect("client")
}

/// A plain server on `127.0.0.1` that redirects `/start` to `/next` and counts its requests.
async fn plain() -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
    let (listener, port) = rd_http::test_support::listen().await;
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&asked);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut buffer = [0_u8; 2048];
            let read = stream.read(&mut buffer).await.unwrap_or(0);
            let answer: &[u8] = if buffer[..read].starts_with(b"GET /start") {
                b"HTTP/1.1 302 Found\r\nlocation: /next\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            } else {
                b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok"
            };
            let _ = stream.write_all(answer).await;
        }
    });
    (port, asked)
}

async fn asked(
    client: &reqwest::Client,
    source: &Url,
    carries_credential: bool,
) -> Result<rd_plugin_api::HostHttpResponse, rd_core::Failure> {
    exchange(
        client.get(source.clone()),
        source,
        carries_credential,
        DEFAULT_RESPONSE_BYTES,
        LIMITS,
        &crate::OwnEndpoints::default(),
    )
    .await
}

#[tokio::test]
async fn a_credential_sent_over_https_is_not_redirected_to_http() {
    let ca = TestCa::new();
    let (http, requests) = plain().await;
    let (port, _) = tls_service(ca.server(&["127.0.0.1"]), move |_| {
        let target = format!("http://127.0.0.1:{http}/next?key=canary-value");
        Reply::http("302 Found", &[("location", &target)], b"")
    })
    .await;
    let source = url(&format!("https://127.0.0.1:{port}/api?key=canary-value"));
    let client = client(&ca).await;

    let refused = asked(&client, &source, true)
        .await
        .expect_err("the hop leaves https");
    assert_eq!(refused.code.as_deref(), Some("plugin.redirect_not_allowed"));
    assert_eq!(refused.params["target"], "http://127.0.0.1");
    assert!(
        !format!("{refused:?}").contains("canary-value"),
        "{refused:?}"
    );
    let count = || requests.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(count(), 0, "the refused hop was requested");

    // The same redirect of a request without a credential, on the same host.
    let followed = asked(&client, &source, false).await.expect("followed");
    assert_eq!(followed.body, b"ok");
    assert_eq!(count(), 1);
}

/// A provider that is reached over `http` by its own manifest is redirected as before.
#[tokio::test]
async fn a_provider_on_http_keeps_its_redirects() {
    let ca = TestCa::new();
    let (http, requests) = plain().await;
    let source = url(&format!("http://127.0.0.1:{http}/start"));
    let answer = asked(&client(&ca).await, &source, true)
        .await
        .expect("followed");
    assert_eq!(answer.body, b"ok");
    assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[test]
fn only_a_credential_that_began_on_https_is_held_to_it() {
    let (secure, plain) = (url("https://api.test/a"), url("http://api.test/b"));
    assert!(validate_redirect(&secure, &plain, true).is_err());
    assert!(validate_redirect(&secure, &plain, false).is_ok());
    assert!(validate_redirect(&plain, &plain, true).is_ok());
    assert!(validate_redirect(&plain, &secure, true).is_ok());
    assert!(validate_redirect(&secure, &secure, true).is_ok());
}

/// The gate of the invocation, its list of hosts, still holds beside the one of the exchange.
#[tokio::test]
async fn both_gates_have_to_allow_a_hop() {
    let ca = TestCa::new();
    let (http, requests) = plain().await;
    let source = url(&format!("http://127.0.0.1:{http}/start"));
    let client = client(&ca).await;
    let nowhere: rd_http::RedirectGate = Arc::new(|_: &Url| false);
    let answer = rd_http::with_redirect_gate(nowhere, asked(&client, &source, true))
        .await
        .expect("the redirect itself");
    assert_eq!(answer.status, 302);
    assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), 1);
}
