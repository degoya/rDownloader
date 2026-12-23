//! The TLS listener the cases of `provider_transfer_credential.rs` download from, and the
//! resolvers of their providers: the account's credential goes to an address its own plugin
//! gave, so each provider has one.

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use rd_core::{AccountId, Failure, FailureKind};
use rd_plugin_api::{AccountStatus, ResolveRequest, ResolvedDownload, Resolver, ResolverMetadata};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

use crate::PAYLOAD;

/// Answers every link with the link itself, as a hoster whose link is the file does.
struct SameAddress(ResolverMetadata);

#[async_trait]
impl Resolver for SameAddress {
    fn metadata(&self) -> &ResolverMetadata {
        &self.0
    }

    fn matches(&self, _url: &url::Url) -> bool {
        true
    }

    async fn check_account(&self, _account_id: AccountId) -> Result<AccountStatus, Failure> {
        Err(Failure::new(FailureKind::Permanent, "not asked here"))
    }

    async fn resolve(&self, request: ResolveRequest) -> Result<ResolvedDownload, Failure> {
        Ok(ResolvedDownload {
            url: request.url,
            file_name: None,
            size: None,
            headers: Vec::new(),
            checksum: None,
            client: request.client,
        })
    }
}

/// The resolver of `provider`.
pub(crate) fn resolver(provider: &str) -> Arc<dyn Resolver> {
    Arc::new(SameAddress(ResolverMetadata {
        plugin_id: rd_core::PluginId::new(),
        name: provider.to_owned(),
        version: "1.0.0".to_owned(),
        provider_slug: provider.to_owned(),
        domains: Vec::new(),
        max_concurrent_downloads: 1,
        max_chunks_per_file: None,
        requires_account: true,
    }))
}

/// Host header, path and `Authorization` of every request the listener saw.
type Seen = Arc<Mutex<Vec<(String, String, Option<String>)>>>;

pub(crate) struct Fixture {
    pub(crate) address: SocketAddr,
    pub(crate) ca_pem: String,
    seen: Seen,
}

impl Fixture {
    pub(crate) fn origin(&self, path: &str) -> url::Url {
        format!("https://127.0.0.1:{}{path}", self.address.port())
            .parse()
            .expect("url")
    }

    pub(crate) fn seen(&self) -> Vec<(String, String, Option<String>)> {
        self.seen.lock().expect("seen").clone()
    }
}

/// Serves `/redirect` (302 to the same path on `localhost`), `/payload` (the file) and
/// `/denied` (401, echoing the `Authorization` it was sent, as a careless server might).
pub(crate) async fn tls_fixture() -> Fixture {
    let mut ca_params = rcgen::CertificateParams::new(Vec::new()).expect("ca params");
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    // rcgen names every certificate `CN=rcgen self signed cert`. Windows reads a leaf whose
    // subject equals its issuer as self-signed and fails it on its own signature
    // (TRUST_E_CERT_SIGNATURE), so the CA gets a name of its own.
    ca_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "rDownloader test CA");
    let ca_key = rcgen::KeyPair::generate().expect("ca key");
    let ca_cert = ca_params.self_signed(&ca_key).expect("ca cert");
    let issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
    let mut server_params =
        rcgen::CertificateParams::new(vec!["localhost".to_owned()]).expect("server params");
    server_params
        .subject_alt_names
        .push(rcgen::SanType::IpAddress(std::net::IpAddr::from([
            127, 0, 0, 1,
        ])));
    let server_key = rcgen::KeyPair::generate().expect("server key");
    let server_cert = server_params
        .signed_by(&server_key, &issuer)
        .expect("server cert");
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let chain = vec![CertificateDer::from(server_cert.der().to_vec())];
    let key = PrivateKeyDer::try_from(server_key.serialize_der()).expect("server key der");
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .and_then(|builder| builder.with_no_client_auth().with_single_cert(chain, key))
        .expect("server config");
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let seen: Seen = Arc::default();
    let log = Arc::clone(&seen);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            let log = Arc::clone(&log);
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(stream).await else {
                    return;
                };
                let mut request = Vec::new();
                let mut buffer = [0_u8; 4096];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    match tls.read(&mut buffer).await {
                        Ok(0) | Err(_) => return,
                        Ok(read) => request.extend_from_slice(&buffer[..read]),
                    }
                }
                let text = String::from_utf8_lossy(&request).into_owned();
                let mut lines = text.lines();
                let mut first = lines.next().unwrap_or_default().split(' ');
                let method = first.next().unwrap_or_default().to_owned();
                let path = first.next().unwrap_or_default().to_owned();
                let header = |name: &str| {
                    text.lines().find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.trim()
                            .eq_ignore_ascii_case(name)
                            .then(|| value.trim().to_owned())
                    })
                };
                let host = header("host").unwrap_or_default();
                let authorization = header("authorization");
                log.lock()
                    .expect("seen")
                    .push((host.clone(), path.clone(), authorization.clone()));
                let port = address.port();
                let response = match path.as_str() {
                    "/redirect" => format!(
                        "HTTP/1.1 302 Found\r\nlocation: https://localhost:{port}/payload\r\n\
                         content-length: 0\r\nconnection: close\r\n\r\n"
                    )
                    .into_bytes(),
                    "/payload" => {
                        let mut head = format!(
                            "HTTP/1.1 200 OK\r\ncontent-type: application/octet-stream\r\n\
                             content-length: {}\r\nconnection: close\r\n\r\n",
                            PAYLOAD.len()
                        )
                        .into_bytes();
                        if method != "HEAD" {
                            head.extend_from_slice(PAYLOAD);
                        }
                        head
                    }
                    _ => {
                        let body = format!("Authorization: {}", authorization.unwrap_or_default());
                        format!(
                            "HTTP/1.1 401 Unauthorized\r\nwww-authenticate: Basic realm=\"x\"\r\n\
                             content-type: text/plain\r\ncontent-length: {}\r\n\
                             connection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .into_bytes()
                    }
                };
                let _ = tls.write_all(&response).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    Fixture {
        address,
        ca_pem: ca_cert.pem(),
        seen,
    }
}
