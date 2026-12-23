//! What a test of a request behind a proxy talks to, here and in the crates that pin through
//! this one (RD-1330-01): a lookup that answers as a rebinding name does, an HTTP proxy that
//! records which target it was asked for, a CA of the test's own and a TLS origin that records
//! the SNI. The proxy sends every tunnel to the loopback port asked for, whatever the address,
//! so a request to a "public" address still reaches a local origin. Another crate's tests take
//! it with the feature `test-support`; the service never does.

use std::{
    collections::BTreeSet,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
};

use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_rustls::TlsAcceptor;

use crate::{HostLookup, LookupFuture};

/// The address a target name answers the check with.
pub const PUBLIC: IpAddr = IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34));

/// What a fixture recorded, one entry per request or connection.
pub type Log = Arc<Mutex<Vec<String>>>;

/// What `log` holds now.
#[must_use]
pub fn entries(log: &Log) -> Vec<String> {
    log.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

fn record(log: &Log, entry: String) {
    log.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(entry);
}

/// Answers every target name with each of `answers` in turn, the last one from then on;
/// `proxy.test` (a SOCKS5 proxy's own name) with loopback, and an address with itself.
pub struct Answers {
    answers: Vec<IpAddr>,
    calls: AtomicUsize,
}

impl Answers {
    /// A name that always answers with [`PUBLIC`].
    #[must_use]
    pub fn steady() -> Arc<Self> {
        Self::with(vec![PUBLIC])
    }

    /// A rebinding name: [`PUBLIC`] for the check, loopback from the next lookup on.
    #[must_use]
    pub fn rebinding() -> Arc<Self> {
        Self::with(vec![PUBLIC, IpAddr::V4(Ipv4Addr::LOCALHOST)])
    }

    /// A name with no address here, as in a network where only the proxy resolves.
    #[must_use]
    pub fn nothing() -> Arc<Self> {
        Self::with(Vec::new())
    }

    fn with(answers: Vec<IpAddr>) -> Arc<Self> {
        Arc::new(Self {
            answers,
            calls: AtomicUsize::new(0),
        })
    }
}

impl HostLookup for Answers {
    fn lookup<'a>(&'a self, host: &'a str) -> LookupFuture<'a> {
        let answer = if let Ok(address) = host.parse::<IpAddr>() {
            vec![address]
        } else if host == "proxy.test" {
            vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]
        } else {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            self.answers
                .get(call)
                .or(self.answers.last())
                .copied()
                .into_iter()
                .collect()
        };
        Box::pin(async move { Ok(answer) })
    }
}

/// A certificate authority of the test's own, which no platform store trusts.
pub struct TestCa {
    pub pem: String,
    issuer: rcgen::Issuer<'static, rcgen::KeyPair>,
}

impl TestCa {
    /// # Panics
    /// When the certificate cannot be made, which only a test sees.
    #[must_use]
    pub fn new() -> Self {
        let mut params = rcgen::CertificateParams::new(Vec::new()).expect("ca params");
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        // A name of its own: Windows reads a leaf whose subject equals its issuer as
        // self-signed (see `tests/auth_profile_client.rs`).
        params.distinguished_name.push(
            rcgen::DnType::CommonName,
            "rDownloader pinned proxy test CA",
        );
        let key = rcgen::KeyPair::generate().expect("ca key");
        let pem = params.self_signed(&key).expect("ca cert").pem();
        Self {
            pem,
            issuer: rcgen::Issuer::new(params, key),
        }
    }

    /// A server configuration with a certificate for `names`, each a DNS name or an address.
    ///
    /// # Panics
    /// When the certificate cannot be made, which only a test sees.
    #[must_use]
    pub fn server(&self, names: &[&str]) -> Arc<ServerConfig> {
        let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
        let params = rcgen::CertificateParams::new(names).expect("server params");
        let key = rcgen::KeyPair::generate().expect("server key");
        let certificate = params.signed_by(&key, &self.issuer).expect("server cert");
        let mut config = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("TLS protocol versions")
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(certificate.der().to_vec())],
            PrivateKeyDer::try_from(key.serialize_der()).expect("server key der"),
        )
        .expect("server config");
        // The hand-written response below is HTTP/1.1; reqwest would offer h2 as well.
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Arc::new(config)
    }
}

impl Default for TestCa {
    fn default() -> Self {
        Self::new()
    }
}

const OK: &[u8] = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok";

/// A TLS origin that answers `ok` and records the SNI each handshake carried (`-` for none).
pub async fn tls_origin(config: Arc<ServerConfig>) -> (u16, Log) {
    let (listener, port) = listen().await;
    let log = Log::default();
    let seen = Arc::clone(&log);
    let acceptor = TlsAcceptor::from(config);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (acceptor, seen) = (acceptor.clone(), Arc::clone(&seen));
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(stream).await else {
                    return;
                };
                let sni = tls.get_ref().1.server_name().unwrap_or("-").to_owned();
                record(&seen, sni);
                read_head(&mut tls).await;
                let _ = tls.write_all(OK).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    (port, log)
}

/// An HTTP proxy that records each request line, with ` | <Proxy-Authorization>` when one
/// came, and opens every `CONNECT` tunnel to the loopback port asked for. Anything else gets
/// `502`. Over TLS with `tls`.
pub async fn connect_proxy(tls: Option<Arc<ServerConfig>>) -> (u16, Log) {
    let (listener, port) = listen().await;
    let log = Log::default();
    let seen = Arc::clone(&log);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let seen = Arc::clone(&seen);
            match &tls {
                Some(config) => {
                    let acceptor = TlsAcceptor::from(Arc::clone(config));
                    tokio::spawn(async move {
                        if let Ok(stream) = acceptor.accept(stream).await {
                            tunnel(stream, seen).await;
                        }
                    });
                }
                None => {
                    tokio::spawn(tunnel(stream, seen));
                }
            }
        }
    });
    (port, log)
}

async fn tunnel<S: AsyncRead + AsyncWrite + Unpin>(mut stream: S, seen: Log) {
    let head = read_head(&mut stream).await;
    let line = head.lines().next().unwrap_or_default().to_owned();
    let authorization = head.lines().find_map(|header| {
        let (name, value) = header.split_once(':')?;
        name.eq_ignore_ascii_case("proxy-authorization")
            .then(|| value.trim().to_owned())
    });
    let entry = match authorization {
        Some(value) => format!("{line} | {value}"),
        None => line.clone(),
    };
    record(&seen, entry);
    let port = line
        .strip_prefix("CONNECT ")
        .and_then(|rest| rest.split(' ').next())
        .and_then(|target| target.rsplit(':').next())
        .and_then(|port| port.parse::<u16>().ok());
    let origin = match port {
        Some(port) => TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.ok(),
        None => None,
    };
    let Some(mut origin) = origin else {
        let _ = stream
            .write_all(
                b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            )
            .await;
        return;
    };
    let _ = stream
        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
        .await;
    let _ = tokio::io::copy_bidirectional(&mut stream, &mut origin).await;
}

/// An HTTP proxy that answers every request with `status` and records each request line.
pub async fn refusing_proxy(status: u16) -> (u16, Log) {
    let (listener, port) = listen().await;
    let log = Log::default();
    let seen = Arc::clone(&log);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let head = read_head(&mut stream).await;
            let line = head.lines().next().unwrap_or_default().to_owned();
            record(&seen, line);
            let answer = format!("HTTP/1.1 {status} Refused\r\ncontent-length: 0\r\n\r\n");
            let _ = stream.write_all(answer.as_bytes()).await;
        }
    });
    (port, log)
}

/// A listener on a free loopback port, and the port.
///
/// # Panics
/// When no port can be bound, which only a test sees.
pub async fn listen() -> (TcpListener, u16) {
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .await
        .expect("bind");
    let port = listener.local_addr().expect("address").port();
    fixture_ports().insert(port);
    (listener, port)
}

/// The ports of [`listen`], which stand for the port of `https` where a credential may go to no
/// other ([`crate::QueryCredential::admits`]).
fn fixture_ports() -> std::sync::MutexGuard<'static, BTreeSet<u16>> {
    static PORTS: Mutex<BTreeSet<u16>> = Mutex::new(BTreeSet::new());
    PORTS.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn is_fixture_port(port: u16) -> bool {
    fixture_ports().contains(&port)
}

/// Makes `port` one like any other: a service beside the provider's own.
pub fn forget_fixture_port(port: u16) {
    fixture_ports().remove(&port);
}

/// Reads a request head byte by byte, so nothing after it is taken from the stream.
pub async fn read_head<S: AsyncRead + Unpin>(stream: &mut S) -> String {
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte).await {
            Ok(1) => head.push(byte[0]),
            _ => break,
        }
    }
    String::from_utf8_lossy(&head).into_owned()
}

/// What [`tls_service`] does with one request.
pub enum Reply {
    /// These bytes, and the connection ends. A `HEAD` gets them without the body.
    Send(Vec<u8>),
    /// These bytes, over a connection that stays open: a server that stops halfway, or with
    /// none at all one that never answers.
    Stall(Vec<u8>),
}

impl Reply {
    /// An HTTP/1.1 answer of `status` (`200 OK`) with `headers`, its length and `body`.
    #[must_use]
    pub fn http(status: &str, headers: &[(&str, &str)], body: &[u8]) -> Self {
        let mut answer = format!("HTTP/1.1 {status}\r\n");
        for (name, value) in headers {
            answer.push_str(&format!("{name}: {value}\r\n"));
        }
        answer.push_str(&format!(
            "content-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        ));
        let mut bytes = answer.into_bytes();
        bytes.extend_from_slice(body);
        Self::Send(bytes)
    }

    /// `body` as a file server gives it to the request `head`: whole, or the `Range` it asks
    /// for, under a validator that lets a transfer be resumed.
    #[must_use]
    pub fn file(head: &str, body: &[u8]) -> Self {
        let total = body.len();
        let asked = head
            .lines()
            .find_map(|line| line.strip_prefix("range: bytes="))
            .and_then(|range| range.split_once('-'))
            .and_then(|(from, to)| {
                let to = to.parse().map_or(total, |last: usize| last + 1);
                Some((from.parse::<usize>().ok()?, to.min(total)))
            });
        let common = [
            ("content-type", "application/octet-stream"),
            ("accept-ranges", "bytes"),
            ("etag", "\"v1\""),
        ];
        match asked.filter(|(from, to)| from < to) {
            Some((from, to)) => {
                let range = format!("bytes {from}-{}/{total}", to - 1);
                let mut headers = common.to_vec();
                headers.push(("content-range", &range));
                Self::http("206 Partial Content", &headers, &body[from..to])
            }
            None => Self::http("200 OK", &common, body),
        }
    }
}

/// A TLS origin that answers each request as `answer` decides from its head, and records every
/// head it got (RD-1630-08).
pub async fn tls_service(
    config: Arc<ServerConfig>,
    answer: impl Fn(&str) -> Reply + Send + Sync + 'static,
) -> (u16, Log) {
    let (listener, port) = listen().await;
    let log = Log::default();
    let seen = Arc::clone(&log);
    let acceptor = TlsAcceptor::from(config);
    let answer = Arc::new(answer);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (acceptor, seen, answer) =
                (acceptor.clone(), Arc::clone(&seen), Arc::clone(&answer));
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(stream).await else {
                    return;
                };
                let head = read_head(&mut tls).await;
                if head.is_empty() {
                    return;
                }
                record(&seen, head.clone());
                let (mut bytes, stays) = match answer(&head) {
                    Reply::Send(bytes) => (bytes, false),
                    Reply::Stall(bytes) => (bytes, true),
                };
                if head.starts_with("HEAD ")
                    && let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n")
                {
                    bytes.truncate(end + 4);
                }
                let _ = tls.write_all(&bytes).await;
                if stays {
                    let _ = tls.flush().await;
                    std::future::pending::<()>().await;
                }
                let _ = tls.shutdown().await;
            });
        }
    });
    (port, log)
}
