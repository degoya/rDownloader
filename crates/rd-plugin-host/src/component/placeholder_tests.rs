//! RD-1650-12: an address a plugin gets back names what the host put into the request by its
//! placeholder -- in the final address, in the headers that hold an address and in a failure,
//! however the server wrote it.

use rd_http::test_support::{listen, read_head};
use rd_plugin_api::ClientIdentity;
use tokio::io::AsyncWriteExt;
use wasmtime::Store;

use super::{
    redaction_tests::{TOKEN, host_with_token},
    wit_http,
    wit_types::Failure,
};
use crate::{PluginLimits, SandboxEngine, runtime::PluginStoreState};

/// A server that answers each path as `answer` says: status line, headers and body.
async fn server(answer: fn(&str) -> (String, &'static str)) -> u16 {
    let (listener, port) = listen().await;
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let head = read_head(&mut stream).await;
            let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
            let (head, body) = answer(&path);
            let reply = format!(
                "HTTP/1.1 {head}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });
    port
}

/// An invocation that was granted [`TOKEN`] and the person's own server on this machine.
async fn invocation(directory: &std::path::Path) -> Store<PluginStoreState> {
    let (host, reference) = host_with_token(directory).await;
    let mut store = SandboxEngine::new(PluginLimits::default())
        .expect("sandbox")
        .create_extension_store(
            vec!["127.0.0.1".to_owned()],
            Some(host),
            ClientIdentity {
                account_id: None,
                proxy_profile_id: None,
                tls_revision: 0,
            },
            Some(reference),
            false,
        )
        .expect("store");
    store.data_mut().own_network = true;
    store
}

async fn get(
    store: &mut Store<PluginStoreState>,
    url: String,
) -> Result<wit_http::HttpResponse, Failure> {
    wit_http::Host::http_request(
        store.data_mut(),
        "GET".to_owned(),
        url,
        Vec::new(),
        Vec::new(),
        Vec::new(),
    )
    .await
}

/// Every byte of [`TOKEN`] percent-encoded, with small hex digits.
fn encoded() -> String {
    TOKEN.bytes().map(|byte| format!("%{byte:02x}")).collect()
}

#[tokio::test]
async fn the_final_address_names_the_placeholder() {
    let directory = tempfile::tempdir().expect("tempdir");
    let port = server(|path| match path {
        "/plain/webhook-token-4711" => (
            "302 Found\r\nlocation: /next?from=/webhook-token-4711/&keep=%2fA".to_owned(),
            "",
        ),
        "/encoded/webhook-token-4711" => {
            (format!("302 Found\r\nlocation: /next/{}", encoded()), "")
        }
        _ => ("200 OK".to_owned(), "ok"),
    })
    .await;
    let mut store = invocation(directory.path()).await;
    let base = format!("http://127.0.0.1:{port}");

    for (asked, answered) in [
        ("/hook/{{secret}}", "/hook/{{secret}}"),
        ("/plain/{{secret}}", "/next?from=/{{secret}}/&keep=%2fA"),
        ("/encoded/{{secret}}", "/next/{{secret}}"),
    ] {
        let answer = get(&mut store, format!("{base}{asked}"))
            .await
            .expect("answer");
        assert_eq!(answer.status, 200, "{asked}");
        assert_eq!(answer.final_url, format!("{base}{answered}"), "{asked}");
    }
}

/// A later request of the invocation that names no placeholder is answered by the same rule,
/// and an address without the value comes back byte for byte.
#[tokio::test]
async fn the_rule_holds_for_the_whole_invocation() {
    let directory = tempfile::tempdir().expect("tempdir");
    let port = server(|path| match path {
        "/again" => (
            "302 Found\r\nlocation: /next?key=webhook-token-4711".to_owned(),
            "",
        ),
        _ => ("200 OK".to_owned(), "ok"),
    })
    .await;
    let mut store = invocation(directory.path()).await;
    let base = format!("http://127.0.0.1:{port}");
    get(&mut store, format!("{base}/{{{{secret}}}}"))
        .await
        .expect("answer");

    let again = get(&mut store, format!("{base}/again"))
        .await
        .expect("answer");
    assert_eq!(again.final_url, format!("{base}/next?key={{{{secret}}}}"));

    let untouched = format!("{base}/a%2fb/%C3%A4+c?x=%7B&webhook=token");
    let answer = get(&mut store, untouched.clone()).await.expect("answer");
    assert_eq!(answer.final_url, untouched);
}

#[tokio::test]
async fn a_header_that_holds_an_address_names_the_placeholder() {
    let directory = tempfile::tempdir().expect("tempdir");
    let port = server(|_| {
        (
            format!(
                "200 OK\r\nlocation: /files/{}\r\nrefresh: 5; url=/w?t={TOKEN}\r\n\
                 link: </p/{TOKEN}>; rel=\"next\"\r\nx-ticket: 4711",
                encoded()
            ),
            "ok",
        )
    })
    .await;
    let mut store = invocation(directory.path()).await;

    let answer = get(
        &mut store,
        format!("http://127.0.0.1:{port}/{{{{secret}}}}"),
    )
    .await
    .expect("answer");
    for (name, value) in [
        ("location", "/files/{{secret}}"),
        ("refresh", "5; url=/w?t={{secret}}"),
        ("link", "</p/{{secret}}>; rel=\"next\""),
        ("x-ticket", "4711"),
    ] {
        assert!(
            answer
                .headers
                .iter()
                .any(|(header, held)| header == name && held == value),
            "{name}: {:?}",
            answer.headers
        );
    }
}

#[tokio::test]
async fn a_refused_redirect_names_the_placeholder() {
    let directory = tempfile::tempdir().expect("tempdir");
    let port = server(|_| {
        (
            format!("302 Found\r\nlocation: http://{TOKEN}.example/{TOKEN}"),
            "",
        )
    })
    .await;
    let mut store = invocation(directory.path()).await;

    let refused = get(
        &mut store,
        format!("http://127.0.0.1:{port}/{{{{secret}}}}"),
    )
    .await
    .expect_err("outside the plugin's hosts");
    assert_eq!(
        refused.code.as_deref(),
        Some("plugin.redirect_outside_domains")
    );
    assert!(
        refused
            .params
            .iter()
            .any(|(name, value)| name == "host" && value == "{{secret}}.example"),
        "{refused:?}"
    );
    assert!(!format!("{refused:?}").contains(TOKEN), "{refused:?}");
}

/// The plugin's log masks the percent-encoded spelling as it masks the plain one.
#[tokio::test]
async fn an_encoded_value_is_masked_in_the_plugins_log() {
    let directory = tempfile::tempdir().expect("tempdir");
    let port = server(|_| ("200 OK".to_owned(), "ok")).await;
    let mut store = invocation(directory.path()).await;
    get(
        &mut store,
        format!("http://127.0.0.1:{port}/{{{{secret}}}}"),
    )
    .await
    .expect("answer");

    let twice = encoded().replace('%', "%25");
    assert_eq!(
        store
            .data()
            .redact_log(&format!("a {TOKEN} b {} c {twice} d %41", encoded())),
        "a [REDACTED] b [REDACTED] c [REDACTED] d %41"
    );
}
