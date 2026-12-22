//! Added by rDownloader (RD-1620-15), see `PATCHES.md`: what an announce may reach and how much
//! of an answer is taken.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use parking_lot::RwLock;
use url::Url;

/// Time an announce over HTTP may take, from the connection to the last byte.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
/// Largest answer read. A few hundred peers take a few kilobytes.
pub const DEFAULT_MAX_BYTES: usize = 1024 * 1024;

/// The rules for announces, set by the program with [`set_announce_guard`].
#[derive(Clone)]
pub struct AnnounceGuard {
    /// Makes the HTTP announces in place of the session's client; its redirect policy and its
    /// resolver are where redirects and names are judged.
    pub http_client: reqwest::Client,
    /// Whether an address may be asked: a literal one over HTTP, every one over UDP.
    pub may_ask: Arc<dyn Fn(IpAddr) -> bool + Send + Sync>,
    pub timeout: Duration,
    pub max_bytes: usize,
}

static GUARD: RwLock<Option<AnnounceGuard>> = RwLock::new(None);

/// Sets the rules for the torrents started from here on; one started before keeps its own.
pub fn set_announce_guard(guard: AnnounceGuard) {
    *GUARD.write() = Some(guard);
}

/// The rules in force, or `client` with the default limits when the program set none.
pub(crate) fn current(client: reqwest::Client) -> AnnounceGuard {
    GUARD.read().clone().unwrap_or_else(|| AnnounceGuard {
        http_client: client,
        may_ask: Arc::new(|_| true),
        timeout: DEFAULT_TIMEOUT,
        max_bytes: DEFAULT_MAX_BYTES,
    })
}

impl AnnounceGuard {
    /// The body of a successful answer to `url`.
    pub(crate) async fn get(&self, url: Url) -> anyhow::Result<Vec<u8>> {
        let literal = match url.host() {
            Some(url::Host::Ipv4(address)) => Some(IpAddr::V4(address)),
            Some(url::Host::Ipv6(address)) => Some(IpAddr::V6(address)),
            _ => None,
        };
        if let Some(address) = literal {
            self.permit(address)?;
        }
        // The timeout covers the body as well, however slowly it arrives.
        let mut response = self
            .http_client
            .get(url)
            .timeout(self.timeout)
            .send()
            .await?;
        if !response.status().is_success() {
            anyhow::bail!("tracker responded with {:?}", response.status());
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.context("reading the answer")? {
            // Counted as it arrives: a declared length is a claim, and a chunked or compressed
            // answer has none that says what comes out of it.
            if body.len() + chunk.len() > self.max_bytes {
                anyhow::bail!("tracker answered with more than {} bytes", self.max_bytes);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }

    pub(crate) fn permit(&self, address: IpAddr) -> anyhow::Result<()> {
        if (self.may_ask)(address) {
            Ok(())
        } else {
            anyhow::bail!("tracker address {address} may not be asked")
        }
    }
}
