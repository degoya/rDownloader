//! RD-1670-01 — the gateway a download tool is held to its address rule by: what it admits, what
//! it refuses, and what it says about it afterwards.

use std::{
    net::{IpAddr, Ipv4Addr},
    sync::Arc,
};

use rd_core::{Failure, FailureKind};
use secrecy::{ExposeSecret as _, SecretString};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpStream,
};
use url::Url;

use super::{GatewayRoute, ToolGateway};
use crate::{
    AddressPolicy, EnvironmentProxy, HostLookup, LookupFuture, NameResolution, ProxyCredentials,
    test_support::{
        Answers, Log, PUBLIC, connect_proxy, entries, listen, read_head, refusing_proxy,
    },
};

const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// Every name answers with these.
struct Fixed(Vec<IpAddr>);

impl HostLookup for Fixed {
    fn lookup<'a>(&'a self, _host: &'a str) -> LookupFuture<'a> {
        let answer = self.0.clone();
        Box::pin(async move { Ok(answer) })
    }
}

fn direct() -> GatewayRoute<'static> {
    GatewayRoute::Environment(Box::new(EnvironmentProxy::given(None, None, None)))
}

fn gateway(policy: AddressPolicy, answer: Vec<IpAddr>) -> ToolGateway {
    ToolGateway::start_with_lookup(policy, direct(), Arc::new(Fixed(answer))).expect("gateway")
}

fn internet() -> AddressPolicy {
    AddressPolicy::new(false)
}

fn internal() -> Failure {
    Failure::coded(FailureKind::Permanent, "test.internal", "internal")
}

fn code(gateway: &ToolGateway) -> Option<String> {
    gateway.failure(internal).and_then(|failure| failure.code)
}

/// The gateway's port and the `Proxy-Authorization` header its tool sends.
fn way_in(gateway: &ToolGateway) -> (u16, String) {
    use base64::Engine as _;
    let address = Url::parse(gateway.address().expose_secret()).expect("address");
    let login = format!(
        "{}:{}",
        address.username(),
        address.password().expect("password")
    );
    let encoded = base64::engine::general_purpose::STANDARD.encode(login);
    (
        address.port().expect("port"),
        format!("Proxy-Authorization: Basic {encoded}\r\n"),
    )
}

/// Sends `text` with the gateway's login after its first line; the whole answer.
async fn ask(gateway: &ToolGateway, first: &str, rest: &str) -> String {
    let (port, login) = way_in(gateway);
    send(port, &format!("{first}\r\n{login}{rest}")).await
}

async fn send(port: u16, text: &str) -> String {
    let mut stream = TcpStream::connect((LOOPBACK, port)).await.expect("connect");
    stream.write_all(text.as_bytes()).await.expect("request");
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.expect("answer");
    String::from_utf8(answer).expect("text")
}

/// An origin that records each request's head and body and answers with `answer`, keeping the
/// connection open as a server that ignores `Connection: close` would.
async fn origin(answer: &'static str) -> (u16, Log) {
    let (listener, port) = listen().await;
    let log = Log::default();
    let seen = Arc::clone(&log);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let seen = Arc::clone(&seen);
            tokio::spawn(async move {
                let mut request = read_head(&mut stream).await;
                if request.contains("Content-Length: 4") {
                    let mut body = [0_u8; 4];
                    stream.read_exact(&mut body).await.expect("body");
                    request.push_str(&String::from_utf8_lossy(&body));
                }
                seen.lock().expect("log").push(request);
                stream.write_all(answer.as_bytes()).await.expect("answer");
                let mut more = [0_u8; 64];
                while stream.read(&mut more).await.is_ok_and(|read| read > 0) {
                    let text = String::from_utf8_lossy(&more).into_owned();
                    seen.lock().expect("log").push(format!("MORE {text}"));
                }
            });
        }
    });
    (port, log)
}

/// Nothing else on this machine may use the gateway, and with it the person's proxy.
#[tokio::test]
async fn only_the_runs_own_tool_is_let_in() {
    let gateway = gateway(internet().with_loopback(), vec![LOOPBACK]);
    let (origin, seen) = origin("HTTP/1.1 200 OK\r\n\r\n").await;
    let (port, _) = way_in(&gateway);
    for login in ["", "Proxy-Authorization: Basic cmQ6d3Jvbmc=\r\n"] {
        let answer = send(
            port,
            &format!("CONNECT files.test:{origin} HTTP/1.1\r\n{login}\r\n"),
        )
        .await;
        assert!(answer.starts_with("HTTP/1.1 407 "), "{answer}");
        assert!(answer.contains("Proxy-Authenticate: Basic"), "{answer}");
    }
    assert!(entries(&seen).is_empty());
    assert_eq!(code(&gateway), None);
}

/// A redirect, a manifest or a name into the own network ends here, however it is spelled.
#[tokio::test]
async fn an_address_the_rule_refuses_is_never_connected() {
    let private = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10));
    for (answer, target) in [
        (vec![LOOPBACK], "files.test"),
        // One refused address among the answers refuses the name.
        (vec![PUBLIC, private], "files.test"),
        (vec![PUBLIC], "127.0.0.1"),
        (vec![PUBLIC], "[::1]"),
        (vec![PUBLIC], "[::ffff:127.0.0.1]"),
        (vec![PUBLIC], "169.254.169.254"),
        (vec![LOOPBACK], "2130706433"),
    ] {
        let (origin, seen) = origin("HTTP/1.1 200 OK\r\n\r\n").await;
        for first in [
            format!("CONNECT {target}:{origin} HTTP/1.1"),
            format!("GET http://{target}:{origin}/ HTTP/1.1"),
        ] {
            let gateway = gateway(internet(), answer.clone());
            let said = ask(&gateway, &first, "\r\n").await;
            assert!(said.starts_with("HTTP/1.1 403 "), "{first}: {said}");
            assert_eq!(code(&gateway).as_deref(), Some("test.internal"), "{first}");
        }
        assert!(entries(&seen).is_empty(), "{target}");
    }
}

/// The ports a rule refuses on this machine hold here as for a redirect of the service's own.
#[tokio::test]
async fn a_refused_port_is_refused_behind_a_name_too() {
    let (origin, seen) = origin("HTTP/1.1 200 OK\r\n\r\n").await;
    let policy = internet()
        .with_loopback()
        .refusing_redirects_on_this_machine(&[origin], None);
    let gateway = gateway(policy, vec![LOOPBACK]);
    let first = format!("CONNECT files.test:{origin} HTTP/1.1");
    let said = ask(&gateway, &first, "\r\n").await;
    assert!(said.starts_with("HTTP/1.1 403 "), "{said}");
    assert!(entries(&seen).is_empty());
}

#[tokio::test]
async fn a_tunnel_carries_both_directions_untouched() {
    let (origin, seen) = origin("raw answer").await;
    let gateway = gateway(internet().with_loopback(), vec![LOOPBACK]);
    let (port, login) = way_in(&gateway);
    let mut stream = TcpStream::connect((LOOPBACK, port)).await.expect("connect");
    // The client's first bytes may come with the request.
    let request = format!("CONNECT files.test:{origin} HTTP/1.1\r\n{login}\r\nhello\r\n\r\n");
    stream.write_all(request.as_bytes()).await.expect("request");
    let head = read_head(&mut stream).await;
    assert!(head.starts_with("HTTP/1.1 200 "), "{head}");
    let mut answer = [0_u8; 10];
    stream.read_exact(&mut answer).await.expect("answer");
    assert_eq!(&answer, b"raw answer");
    assert_eq!(entries(&seen), ["hello\r\n\r\n"]);
}

/// A plain request goes on in origin form, without what was meant for the proxy, and is the
/// only one on its connection; the tool is told so in the answer.
#[tokio::test]
async fn a_plain_request_is_relayed_alone() {
    let (origin, seen) = origin(
        "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\
         Connection: keep-alive\r\nX-Kept: yes\r\n\r\nok",
    )
    .await;
    let gateway = gateway(internet().with_loopback(), vec![LOOPBACK]);
    let (port, login) = way_in(&gateway);
    let mut stream = TcpStream::connect((LOOPBACK, port)).await.expect("connect");
    let request = format!(
        "POST http://user:word@files.test:{origin}/a?b=1#c HTTP/1.1\r\n{login}\
         Host: elsewhere.test\r\nContent-Length: 4\r\nConnection: X-Hop\r\nX-Hop: 1\r\n\
         Proxy-Connection: keep-alive\r\nCookie: a=b\r\n\r\nbody\
         GET http://second.test/ HTTP/1.1\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.expect("request");
    assert_eq!(
        read_head(&mut stream).await,
        "HTTP/1.1 100 Continue\r\n\r\n"
    );
    assert_eq!(
        read_head(&mut stream).await,
        "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nX-Kept: yes\r\nConnection: close\r\n\r\n"
    );
    let mut body = [0_u8; 2];
    stream.read_exact(&mut body).await.expect("body");
    assert_eq!(&body, b"ok");
    let first = format!(
        "POST /a?b=1 HTTP/1.1\r\nHost: files.test:{origin}\r\nContent-Length: 4\r\n\
         Cookie: a=b\r\nConnection: close\r\n\r\nbody"
    );
    assert_eq!(entries(&seen), [first]);
}

#[tokio::test]
async fn what_is_not_http_is_not_relayed() {
    let gateway = gateway(internet().with_loopback(), vec![LOOPBACK]);
    for (first, status) in [
        ("GET ftp://files.test/a HTTP/1.1", "501"),
        ("GET /origin/form HTTP/1.1", "400"),
        ("CONNECT files.test HTTP/1.1", "400"),
        ("GET http://files.test/ SMTP", "400"),
        ("GET http:///a HTTP/1.1", "400"),
    ] {
        let said = ask(&gateway, first, "\r\n").await;
        assert!(
            said.starts_with(&format!("HTTP/1.1 {status} ")),
            "{first}: {said}"
        );
    }
    assert_eq!(code(&gateway), None);
}

async fn behind(
    proxy: u16,
    resolution: NameResolution,
    lookup: Arc<dyn HostLookup>,
) -> ToolGateway {
    let credentials = ProxyCredentials {
        username: "alice".to_owned(),
        password: SecretString::from("secret".to_owned()),
    };
    ToolGateway::start_with_lookup(
        internet(),
        GatewayRoute::Profile {
            endpoint: &format!("http://127.0.0.1:{proxy}").parse().expect("proxy"),
            credentials: Some(&credentials),
            resolution,
            custom_ca_pem: &[],
        },
        lookup,
    )
    .expect("gateway")
}

/// A profile's proxy gets the checked address, or the name when it resolves names itself.
#[tokio::test]
async fn a_profile_is_kept_behind_the_gateway() {
    for (resolution, lookup, target) in [
        (NameResolution::Here, Answers::steady(), PUBLIC.to_string()),
        (
            NameResolution::AtProxy,
            Answers::steady(),
            "files.test".to_owned(),
        ),
        // What that setting is for: only the proxy knows the name.
        (
            NameResolution::AtProxy,
            Answers::nothing(),
            "files.test".to_owned(),
        ),
    ] {
        let (origin, seen) = origin("HTTP/1.1 204 No Content\r\n\r\n").await;
        let (proxy, asked) = connect_proxy(None).await;
        let gateway = behind(proxy, resolution, lookup).await;
        let (port, login) = way_in(&gateway);
        let mut stream = TcpStream::connect((LOOPBACK, port)).await.expect("connect");
        let request = format!("GET http://files.test:{origin}/ HTTP/1.1\r\n{login}\r\n");
        stream.write_all(request.as_bytes()).await.expect("request");
        let head = read_head(&mut stream).await;
        assert!(head.starts_with("HTTP/1.1 204 "), "{head}");
        assert_eq!(entries(&seen).len(), 1);
        assert_eq!(
            entries(&asked),
            [format!(
                "CONNECT {target}:{origin} HTTP/1.1 | Basic YWxpY2U6c2VjcmV0"
            )]
        );
    }
}

#[tokio::test]
async fn a_refused_name_reaches_no_proxy() {
    for resolution in [NameResolution::Here, NameResolution::AtProxy] {
        let (proxy, asked) = connect_proxy(None).await;
        let gateway = behind(proxy, resolution, Arc::new(Fixed(vec![LOOPBACK]))).await;
        let said = ask(&gateway, "CONNECT files.test:443 HTTP/1.1", "\r\n").await;
        assert!(said.starts_with("HTTP/1.1 403 "), "{said}");
        assert!(entries(&asked).is_empty());
        assert_eq!(code(&gateway).as_deref(), Some("test.internal"));
    }
}

#[tokio::test]
async fn what_the_proxy_says_is_kept_for_the_failure() {
    let connect = "CONNECT files.test:443 HTTP/1.1";
    let (proxy, _) = refusing_proxy(403).await;
    let gateway = behind(proxy, NameResolution::Here, Answers::steady()).await;
    let said = ask(&gateway, connect, "\r\n").await;
    assert!(said.starts_with("HTTP/1.1 502 "), "{said}");
    assert_eq!(code(&gateway).as_deref(), Some("proxy.tunnel_refused"));

    // The refused login is passed on: the runners read it in the tool's own words.
    let (proxy, asked) = refusing_proxy(407).await;
    let gateway = behind(proxy, NameResolution::Here, Answers::steady()).await;
    let said = ask(&gateway, connect, "\r\n").await;
    assert!(
        said.starts_with("HTTP/1.1 407 Proxy Authentication Required\r\n"),
        "{said}"
    );
    assert_eq!(entries(&asked).len(), 1);
    assert_eq!(code(&gateway), None);

    let (proxy, asked) = connect_proxy(None).await;
    let gateway = behind(proxy, NameResolution::Here, Answers::nothing()).await;
    let said = ask(&gateway, connect, "\r\n").await;
    assert!(said.starts_with("HTTP/1.1 502 "), "{said}");
    assert!(entries(&asked).is_empty());
    assert_eq!(code(&gateway).as_deref(), Some("proxy.name_unresolved"));
}

/// Without a profile the environment's proxy stays in use, as the tool itself would have.
#[tokio::test]
async fn the_environments_proxy_is_kept() {
    let (origin, _) = origin("HTTP/1.1 204 No Content\r\n\r\n").await;
    let (proxy, asked) = connect_proxy(None).await;
    let address = format!("http://127.0.0.1:{proxy}");
    let gateway = ToolGateway::start_with_lookup(
        internet(),
        GatewayRoute::Environment(Box::new(EnvironmentProxy::given(
            Some(&address),
            None,
            None,
        ))),
        Answers::steady(),
    )
    .expect("gateway");
    let (port, login) = way_in(&gateway);
    let mut stream = TcpStream::connect((LOOPBACK, port)).await.expect("connect");
    let request = format!("GET http://files.test:{origin}/ HTTP/1.1\r\n{login}\r\n");
    stream.write_all(request.as_bytes()).await.expect("request");
    assert!(read_head(&mut stream).await.starts_with("HTTP/1.1 204 "));
    assert_eq!(
        entries(&asked),
        [format!("CONNECT {PUBLIC}:{origin} HTTP/1.1")]
    );
}

#[tokio::test]
async fn a_dropped_gateway_no_longer_listens() {
    let gateway = gateway(internet(), vec![PUBLIC]);
    let (port, _) = way_in(&gateway);
    drop(gateway);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while TcpStream::connect((LOOPBACK, port)).await.is_ok() {
        assert!(tokio::time::Instant::now() < deadline, "still listening");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}
