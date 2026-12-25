//! The address rule inside a download tool (RD-1670-01).
//!
//! yt-dlp, gallery-dl, streamlink and the ffmpeg they start open their own sockets. The service
//! checks the address it hands them, and after that a redirect, a manifest or a second DNS
//! answer used to be theirs alone. A tool run for a link under an address rule is therefore
//! given this gateway as its proxy: an HTTP proxy on loopback, private to that run by a random
//! password, which resolves every target itself, judges it by the rule and connects to exactly
//! the address it judged — directly, or through the proxy the run would have used.
//!
//! HTTP because it is the one kind of proxy all four of them speak without an extra package.
//! `CONNECT` carries TLS end to end, so the gateway sees a host and a port and nothing else. A
//! plain request arrives in absolute form and goes on in origin form, one request per
//! connection: a client keeps a connection to its *proxy* open across hosts, and a second
//! request relayed on it would reach the first one's server (`tool_gateway_http.rs`).
//!
//! What the gateway refused is kept for the run ([`ToolGateway::failure`]): a tool reports a
//! refused address as an error of its own making, and the person is owed the reason.

use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use anyhow::{Context as _, Result};
use base64::Engine as _;
use rd_core::Failure;
use secrecy::{ExposeSecret as _, SecretString};
use subtle::ConstantTimeEq as _;
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpStream,
    task::AbortHandle,
};
use url::Url;

use super::{
    NameResolution,
    environment::EnvironmentProxy,
    unresolved::unresolved_host,
    upstream::{Io, ProxyRefused, TunnelTarget, Upstream},
};
use crate::{
    AddressPolicy, AddressRefused, HostLookup, ProxyCredentials, SystemLookup, TargetRefusal,
};

#[path = "tool_gateway_http.rs"]
mod http1;

use http1::{Head, Request};

/// How long one of several addresses may take to answer before the next one is tried.
const ADDRESS_TIMEOUT: Duration = Duration::from_secs(8);

/// How the gateway reaches what it admitted.
pub enum GatewayRoute<'a> {
    /// Through the proxy profile the run is held to.
    Profile {
        endpoint: &'a Url,
        credentials: Option<&'a ProxyCredentials>,
        /// Whether the profile's proxy is handed the judged name instead of the address.
        resolution: NameResolution,
        /// What an `https://` proxy's certificate is checked with, beside the platform's roots.
        custom_ca_pem: &'a [Vec<u8>],
    },
    /// Without a profile: the proxy the service's environment names for a target, as the tool
    /// itself would have read it, or none.
    Environment(Box<EnvironmentProxy>),
}

enum Way {
    Profile(Upstream, NameResolution),
    Environment(Box<EnvironmentProxy>),
}

/// Why the gateway did not reach a target, as far as the run's failure tells it.
enum Refusal {
    Address,
    Tunnel(u16),
    Unresolved(String),
}

struct Shared {
    /// The whole `Proxy-Authorization` value of this run's tool. Anything else on this machine
    /// can reach a loopback port, and would otherwise use the person's proxy.
    authorization: SecretString,
    policy: AddressPolicy,
    way: Way,
    lookup: Arc<dyn HostLookup>,
    refusal: Mutex<Option<Refusal>>,
}

/// The gateway of one tool run. It stops listening when it is dropped.
pub struct ToolGateway {
    address: SecretString,
    listener: AbortHandle,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for ToolGateway {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ToolGateway")
            .finish_non_exhaustive()
    }
}

impl ToolGateway {
    /// Opens the gateway for one run under `policy`. Needs the runtime it will serve on.
    pub fn start(policy: AddressPolicy, route: GatewayRoute<'_>) -> Result<Self> {
        Self::start_with_lookup(policy, route, Arc::new(SystemLookup))
    }

    /// [`Self::start`] over `lookup`; a test makes a name answer with anything there.
    pub fn start_with_lookup(
        policy: AddressPolicy,
        route: GatewayRoute<'_>,
        lookup: Arc<dyn HostLookup>,
    ) -> Result<Self> {
        let way = match route {
            GatewayRoute::Profile {
                endpoint,
                credentials,
                resolution,
                custom_ca_pem,
            } => Way::Profile(
                Upstream::new(endpoint, credentials, custom_ca_pem, Arc::clone(&lookup))?,
                resolution,
            ),
            GatewayRoute::Environment(proxies) => Way::Environment(proxies),
        };
        let runtime = tokio::runtime::Handle::try_current()
            .context("a tool's gateway is opened inside the runtime")?;
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .and_then(|listener| listener.set_nonblocking(true).map(|()| listener))
            .context("open the tool gateway on loopback")?;
        let port = listener.local_addr().context("the gateway's port")?.port();
        let token = super::bridge::bridge_token()?;
        let basic = base64::engine::general_purpose::STANDARD.encode(format!("rd:{token}"));
        let shared = Arc::new(Shared {
            authorization: SecretString::from(format!("Basic {basic}")),
            policy,
            way,
            lookup,
            refusal: Mutex::new(None),
        });
        let listener = runtime
            .spawn(accept(listener, Arc::clone(&shared)))
            .abort_handle();
        Ok(Self {
            address: SecretString::from(format!("http://rd:{token}@127.0.0.1:{port}")),
            listener,
            shared,
        })
    }

    /// The gateway as a proxy address, password included: for the tool's environment, never for
    /// an argument list.
    #[must_use]
    pub fn address(&self) -> &SecretString {
        &self.address
    }

    /// Why a target of this run was not reached: `internal` when the rule refused one, else the
    /// proxy's refusal or a name that did not resolve behind it. `None` when nothing was refused.
    /// Asked only once the tool has failed: one that did without the refused target is fine.
    #[must_use]
    pub fn failure(&self, internal: impl FnOnce() -> Failure) -> Option<Failure> {
        let refusal = self
            .shared
            .refusal
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        refusal.as_ref().map(|refusal| match refusal {
            Refusal::Address => internal(),
            Refusal::Tunnel(status) => crate::tunnel_refusal::refused_with(*status),
            Refusal::Unresolved(host) => unresolved_host(host),
        })
    }
}

impl Drop for ToolGateway {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

impl Shared {
    /// Keeps the first refusal; one by the address rule goes before any other.
    fn note(&self, refusal: Refusal) {
        let mut kept = self.refusal.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.is_none() || matches!(refusal, Refusal::Address) {
            *kept = Some(refusal);
        }
    }

    fn admits(&self, head: &Head) -> bool {
        head.header("proxy-authorization").is_some_and(|given| {
            bool::from(
                given
                    .as_bytes()
                    .ct_eq(self.authorization.expose_secret().as_bytes()),
            )
        })
    }

    /// Judges `host`, then connects to exactly what was judged.
    async fn connect(&self, request: &Request) -> Result<(Box<dyn Io>, Vec<u8>), Answer> {
        let (host, port) = (request.host.as_str(), request.port);
        let environment;
        let upstream = match &self.way {
            Way::Profile(upstream, resolution) => Some((upstream, *resolution)),
            Way::Environment(proxies) => {
                environment = self.environment_upstream(proxies, request)?;
                environment
                    .as_ref()
                    .map(|upstream| (upstream, NameResolution::Here))
            }
        };
        let judged = self.judge(request).await;
        let Some((upstream, resolution)) = upstream else {
            let addresses = match judged {
                Ok(addresses) => addresses,
                Err(TargetRefusal::Refused(_)) => return Err(self.refused(host)),
                Err(TargetRefusal::Unresolved(_)) => return Err(Answer::Unresolved),
            };
            return match dial(&addresses, port).await {
                Ok(stream) => Ok((Box::new(stream), Vec::new())),
                Err(_) => Err(Answer::Unreachable),
            };
        };
        let targets: Vec<TunnelTarget> = match (judged, resolution) {
            (Err(TargetRefusal::Refused(_)), _) => return Err(self.refused(host)),
            // The profile says its proxy resolves names: it is handed the judged name, and one
            // this machine cannot resolve is what that setting is for (RD-1320-07).
            (_, NameResolution::AtProxy) if host.parse::<IpAddr>().is_err() => {
                vec![TunnelTarget::Name(host.to_owned(), port)]
            }
            (Ok(addresses), _) => addresses
                .into_iter()
                .map(|address| SocketAddr::new(address, port).into())
                .collect(),
            (Err(TargetRefusal::Unresolved(_)), _) => {
                self.note(Refusal::Unresolved(host.to_owned()));
                return Err(Answer::Unresolved);
            }
        };
        self.tunnel(upstream, targets).await
    }

    /// The first tunnel the proxy opens; its refusal of one address is asked for the next.
    async fn tunnel(
        &self,
        upstream: &Upstream,
        targets: Vec<TunnelTarget>,
    ) -> Result<(Box<dyn Io>, Vec<u8>), Answer> {
        let mut last = Answer::Unreachable;
        for target in targets {
            match upstream.open_tunnel(target).await {
                Ok(tunnel) => return Ok(tunnel),
                Err(error) => {
                    tracing::debug!(%error, "the proxy opened no tunnel for a download tool");
                    let status = error
                        .get_ref()
                        .and_then(|inner| inner.downcast_ref::<ProxyRefused>())
                        .map(|refused| refused.0);
                    if let Some(status) = status {
                        last = Answer::ProxyRefused(status);
                        // The login does not get better with the next address.
                        if status == PROXY_LOGIN {
                            break;
                        }
                    }
                }
            }
        }
        // A refused login is told by its status, which the runners know (`proxy.auth_failed`).
        if let Answer::ProxyRefused(status) = last
            && status != PROXY_LOGIN
        {
            self.note(Refusal::Tunnel(status));
        }
        Err(last)
    }

    /// The environment's proxy for `request`, or `None` when it goes directly.
    fn environment_upstream(
        &self,
        proxies: &EnvironmentProxy,
        request: &Request,
    ) -> Result<Option<Upstream>, Answer> {
        let target = Url::parse(&request.origin()).map_err(|_| Answer::BadRequest)?;
        let Some((endpoint, credentials)) = proxies.for_target(&target) else {
            return Ok(None);
        };
        Upstream::new(
            &endpoint,
            credentials.as_ref(),
            &[],
            Arc::clone(&self.lookup),
        )
        .map(Some)
        // Never past a proxy that is named and cannot be used.
        .map_err(|_| Answer::Unreachable)
    }

    /// What a redirect is judged by — the refused ports and a literal address — and then every
    /// address the name has.
    async fn judge(&self, request: &Request) -> Result<Vec<IpAddr>, TargetRefusal> {
        let host = request.host.as_str();
        if let Some(refused) = Url::parse(&request.origin())
            .ok()
            .and_then(|target| self.policy.hop_refusal(&target))
        {
            return Err(TargetRefusal::Refused(refused));
        }
        let addresses = match host.parse::<IpAddr>() {
            Ok(address) => vec![address],
            // Every other spelling of an address (`2130706433`, `0x7f.1`) is the resolver's to
            // read, and its answer is what is judged.
            Err(_) => self
                .lookup
                .lookup(host)
                .await
                .map_err(TargetRefusal::Unresolved)?,
        };
        let addresses = self.policy.screen(host, addresses)?;
        let local = self.policy.refuses_this_machine_on(Some(request.port));
        match addresses
            .iter()
            .find(|address| local && self.policy.is_this_machine(**address))
        {
            Some(address) => Err(TargetRefusal::Refused(AddressRefused {
                host: host.to_owned(),
                address: Some(*address),
            })),
            None => Ok(addresses),
        }
    }

    fn refused(&self, host: &str) -> Answer {
        tracing::warn!(
            host,
            "a download tool asked for an address its link may not reach; it was not connected"
        );
        self.note(Refusal::Address);
        Answer::AddressRefused
    }
}

/// `407`: the proxy wants another login.
const PROXY_LOGIN: u16 = 407;

/// What the tool is told when it gets no connection.
#[derive(Clone, Copy, Debug)]
enum Answer {
    BadRequest,
    NotSignedIn,
    AddressRefused,
    ProxyRefused(u16),
    Unresolved,
    Unreachable,
    NotSupported,
}

impl Answer {
    fn text(self) -> &'static str {
        match self {
            Self::BadRequest => "400 Bad Request",
            Self::NotSignedIn => {
                "407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"rDownloader\""
            }
            Self::AddressRefused => "403 Address not permitted",
            Self::ProxyRefused(PROXY_LOGIN) => "407 Proxy Authentication Required",
            Self::ProxyRefused(_) => "502 The proxy refused the connection",
            Self::Unresolved => "502 Name or service not known",
            Self::Unreachable => "502 Connection failed",
            Self::NotSupported => "501 Only HTTP and HTTPS",
        }
    }
}

/// The first of `addresses` that answers.
async fn dial(addresses: &[IpAddr], port: u16) -> io::Result<TcpStream> {
    let mut failure = io::Error::from(io::ErrorKind::NotFound);
    for (index, address) in addresses.iter().enumerate() {
        let connecting = TcpStream::connect(SocketAddr::new(*address, port));
        let connected = if index + 1 == addresses.len() {
            connecting.await
        } else {
            match tokio::time::timeout(ADDRESS_TIMEOUT, connecting).await {
                Ok(connected) => connected,
                Err(_) => Err(io::ErrorKind::TimedOut.into()),
            }
        };
        match connected {
            Ok(stream) => {
                stream.set_nodelay(true)?;
                return Ok(stream);
            }
            Err(error) => failure = error,
        }
    }
    Err(failure)
}

async fn accept(listener: std::net::TcpListener, shared: Arc<Shared>) {
    let listener = match tokio::net::TcpListener::from_std(listener) {
        Ok(listener) => listener,
        Err(error) => {
            tracing::warn!(%error, "the tool gateway could not listen");
            return;
        }
    };
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let shared = Arc::clone(&shared);
                tokio::spawn(async move {
                    if let Err(error) = serve(stream, &shared).await {
                        tracing::debug!(%error, "a tool gateway connection ended early");
                    }
                });
            }
            Err(error) => {
                // Out of descriptors, most likely; a pause instead of a busy loop.
                tracing::debug!(%error, "the tool gateway could not accept");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

/// One connection of the tool: one tunnel, or one plain request.
async fn serve(mut client: TcpStream, shared: &Shared) -> io::Result<()> {
    client.set_nodelay(true)?;
    let opened = tokio::time::timeout(crate::CLIENT_CONNECT_TIMEOUT, async {
        let (head, rest) = http1::read_head(&mut client, Vec::new()).await?;
        // Before anything else is looked at: nothing on this machine but the run's own tool.
        if !shared.admits(&head) {
            return Ok(Err(Answer::NotSignedIn));
        }
        let request = match Request::read(&head) {
            Ok(request) => request,
            Err(http1::Unreadable::Scheme) => return Ok(Err(Answer::NotSupported)),
            Err(http1::Unreadable::Malformed) => return Ok(Err(Answer::BadRequest)),
        };
        let connected = shared.connect(&request).await;
        Ok::<_, io::Error>(connected.map(|connected| (head, rest, request, connected)))
    })
    .await;
    let answer = match opened {
        Ok(Ok(Ok((head, rest, request, (mut upstream, leftover))))) => {
            if !request.tunnel {
                return http1::relay(client, upstream, leftover, &head, &request, rest).await;
            }
            client
                .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                .await?;
            client.write_all(&leftover).await?;
            upstream.write_all(&rest).await?;
            tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
            return Ok(());
        }
        Ok(Ok(Err(answer))) => answer,
        Ok(Err(error)) => return Err(error),
        Err(_) => Answer::Unreachable,
    };
    client
        .write_all(
            format!(
                "HTTP/1.1 {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                answer.text()
            )
            .as_bytes(),
        )
        .await?;
    client.shutdown().await?;
    // What is still unread would turn the close into a reset, and the answer with it.
    let mut unread = [0_u8; 4096];
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        while client.read(&mut unread).await? > 0 {}
        Ok::<_, io::Error>(())
    })
    .await;
    Ok(())
}

#[cfg(test)]
#[path = "tool_gateway_tests.rs"]
mod tests;
