//! The hybrid key exchange is offered first and used (RD-1580-22), and a server without it is
//! still served.

use std::sync::Arc;

use rustls::{
    NamedGroup, ServerConfig,
    crypto::{SupportedKxGroup, aws_lc_rs::kx_group},
    pki_types::{PrivateKeyDer, ServerName},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};

use crate::{ClientPurpose, client_builder, tls_client_config};

/// A TLS server that knows `group` alone, answers every connection one HTTP response and
/// reports the group it agreed on.
struct Server {
    port: u16,
    ca_pem: Vec<u8>,
    groups: mpsc::UnboundedReceiver<Option<NamedGroup>>,
}

impl Server {
    async fn start(group: &'static dyn SupportedKxGroup) -> Self {
        let key = rcgen::KeyPair::generate().expect("key");
        let certificate = rcgen::CertificateParams::new(vec!["localhost".to_owned()])
            .expect("params")
            .self_signed(&key)
            .expect("certificate");
        let mut provider = rustls::crypto::aws_lc_rs::default_provider();
        provider.kx_groups = vec![group];
        let config = ServerConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .expect("protocol versions")
            .with_no_client_auth()
            .with_single_cert(
                vec![certificate.der().clone()],
                PrivateKeyDer::Pkcs8(key.serialize_der().into()),
            )
            .expect("server configuration");
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("address").port();
        let (sender, groups) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let Ok(mut stream) = acceptor.accept(stream).await else {
                    continue;
                };
                let group = stream.get_ref().1.negotiated_key_exchange_group();
                let _ = sender.send(group.map(|group| group.name()));
                let mut request = [0_u8; 1024];
                let _ = stream.read(&mut request).await;
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok",
                    )
                    .await;
                let _ = stream.shutdown().await;
            }
        });
        Self {
            port,
            ca_pem: certificate.pem().into_bytes(),
            groups,
        }
    }

    /// The group the service's own configuration agrees on with this server, as the client
    /// sees it.
    async fn own_connection(&mut self) -> Option<NamedGroup> {
        let config = tls_client_config(std::slice::from_ref(&self.ca_pem)).expect("configuration");
        let tcp = TcpStream::connect(("127.0.0.1", self.port))
            .await
            .expect("connect");
        let stream = tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect(ServerName::try_from("localhost").expect("name"), tcp)
            .await
            .expect("handshake");
        let group = stream
            .get_ref()
            .1
            .negotiated_key_exchange_group()
            .map(|group| group.name());
        assert_eq!(self.groups.recv().await, Some(group), "both sides agree");
        group
    }

    /// The group a client of the HTTP pool agrees on, as the server sees it.
    async fn http_request(&mut self) -> Option<NamedGroup> {
        let client = client_builder(ClientPurpose::Service)
            .no_proxy()
            .resolve("localhost", ([127, 0, 0, 1], self.port).into())
            .add_root_certificate(reqwest::Certificate::from_pem(&self.ca_pem).expect("CA"))
            .build()
            .expect("client");
        let answer = client
            .get(format!("https://localhost:{}/", self.port))
            .send()
            .await
            .expect("request");
        assert_eq!(answer.text().await.expect("body"), "ok");
        self.groups.recv().await.flatten()
    }
}

/// The order is rustls's feature `prefer-post-quantum`; without it the hybrid group is offered
/// last and a server picks the classical one.
#[test]
fn the_hybrid_group_is_offered_first() {
    let config = tls_client_config(&[]).expect("configuration");
    let offered: Vec<_> = config
        .crypto_provider()
        .kx_groups
        .iter()
        .map(|group| group.name())
        .collect();
    assert_eq!(
        offered.first(),
        Some(&NamedGroup::X25519MLKEM768),
        "{offered:?}"
    );
    assert!(offered.contains(&NamedGroup::X25519), "{offered:?}");
}

#[tokio::test]
async fn a_server_with_only_the_hybrid_group_is_reached() {
    let mut server = Server::start(kx_group::X25519MLKEM768).await;
    let hybrid = Some(NamedGroup::X25519MLKEM768);
    assert_eq!(server.own_connection().await, hybrid);
    assert_eq!(server.http_request().await, hybrid);
}

#[tokio::test]
async fn a_server_without_the_hybrid_group_is_still_reached() {
    let mut server = Server::start(kx_group::X25519).await;
    let classical = Some(NamedGroup::X25519);
    assert_eq!(server.own_connection().await, classical);
    assert_eq!(server.http_request().await, classical);
}
