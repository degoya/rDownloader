//! TLS configuration for FTPS.
//!
//! The trust decision itself lives in `rd_http::tls_client_config`, so FTPS, ordinary HTTP
//! and the plugin transfer host all augment the platform store with the operator's custom CA
//! in exactly the same way. Only the connector type is specific to suppaftp.

use std::sync::Arc;

use anyhow::Result;
use suppaftp::{
    FtpError, FtpResult,
    tokio::{AsyncRustlsStream, AsyncTlsConnector},
};
use tokio::net::TcpStream;
use tokio_rustls::{TlsConnector, rustls::pki_types::ServerName};

/// suppaftp's own rustls connector, plus the line naming the key exchange (RD-1580-22): the
/// stream it answers does not let the handshake be read afterwards.
pub(crate) struct Connector(TlsConnector);

impl std::fmt::Debug for Connector {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Connector")
    }
}

#[async_trait::async_trait]
impl AsyncTlsConnector for Connector {
    type Stream = AsyncRustlsStream;

    async fn connect(&self, domain: &str, stream: TcpStream) -> FtpResult<Self::Stream> {
        let name = ServerName::try_from(domain.to_owned())
            .map_err(|error| FtpError::SecureError(error.to_string()))?;
        let stream = self
            .0
            .connect(name, stream)
            .await
            .map_err(|error| FtpError::SecureError(error.to_string()))?;
        rd_http::log_key_exchange("ftps", domain, stream.get_ref().1);
        Ok(AsyncRustlsStream::from(stream))
    }
}

/// Builds the connector used for both explicit `AUTH TLS` and implicit FTPS.
///
/// `custom_ca_pem` holds the PEM bundles already parsed by the settings layer, in the same
/// `Vec<Vec<u8>>` shape `rd_http::NetworkDefaults` carries.
pub(crate) fn connector(custom_ca_pem: &[Vec<u8>]) -> Result<Connector> {
    let config = rd_http::tls_client_config(custom_ca_pem)?;
    Ok(Connector(TlsConnector::from(Arc::new(config))))
}
