//! The proxy and the trust a download tool is started with (RD-1240-08).
//!
//! yt-dlp, gallery-dl and streamlink open their own sockets, so the client the queue builds for
//! a file never carries their bytes. Until 1.24 they inherited only the service's own
//! `HTTP(S)_PROXY`, and a person with a proxy profile fetched media, galleries and streams past
//! it. A runner now asks [`ToolNetworkSource::for_file`] for the file's network - the proxy
//! resolved with the precedence every transfer uses (the job's profile, the account's, the
//! global one) and the custom CA - and hands both to its tool.
//!
//! Credentials never reach an argument list, which every process on the machine can read. A
//! profile without credentials goes to the tool as its own option and through the environment;
//! one with credentials only through the child's environment, which only its own user can read.
//! A proxy that cannot be resolved fails the run; it never turns into a direct connection.
//!
//! A run under an address rule (RD-1670-01) gets neither: its tool is given a gateway of its own
//! ([`rd_http::ToolGateway`]), which judges every connection by the rule and reaches what it
//! admits through that same proxy.

use std::path::Path;

use anyhow::{Context, Result};
use rd_core::{AccountId, DownloadFile, Failure, FailureKind, ProxyKind, ProxyProfileId};
use secrecy::ExposeSecret as _;
use url::Url;

use crate::tool_proxy::ToolProxy;

/// The proxy variables the tools read, in both spellings: Python prefers the lower-case one,
/// so a service started with `https_proxy` set would otherwise win over the profile.
const PROXY_VARIABLES: [&str; 6] = [
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
];

/// Exceptions a profile does not have. The HTTP engine ignores the service's own as well.
const NO_PROXY_VARIABLES: [&str; 2] = ["NO_PROXY", "no_proxy"];

/// The CA file OpenSSL (`SSL_CERT_FILE`) and requests (`REQUESTS_CA_BUNDLE`) read.
const TRUST_VARIABLES: [&str; 2] = ["SSL_CERT_FILE", "REQUESTS_CA_BUNDLE"];

/// What a tool prints when it cannot speak the proxy's protocol: yt-dlp without the request
/// handler a scheme needs, requests without PySocks, urllib3 for a scheme it does not know.
const UNSUPPORTED_PROXY_MARKERS: [&str; 3] = [
    "unsupported proxy type",
    "missing dependencies for socks support",
    "proxy url had unsupported scheme",
];

/// What one tool run is started with: the file's proxy and the custom CA.
#[derive(Debug, Default)]
pub struct ToolNetwork {
    proxy: Option<ToolProxy>,
    /// The platform roots plus the custom CA, removed when the run's network is dropped.
    trust_bundle: Option<tempfile::TempPath>,
    /// What the tool is given as its proxy when the run has an address rule (RD-1670-01).
    gateway: Option<rd_http::ToolGateway>,
}

impl ToolNetwork {
    /// No proxy and no custom CA: the tool decides alone, as before RD-1240-08.
    #[must_use]
    pub fn direct() -> Self {
        Self::default()
    }

    /// A network with `proxy` and no custom CA.
    #[must_use]
    pub fn with_proxy(proxy: ToolProxy) -> Self {
        Self {
            proxy: Some(proxy),
            trust_bundle: None,
            gateway: None,
        }
    }

    /// The same network under the address rule `policy`: the tool goes through a gateway that
    /// judges each of its connections (RD-1670-01).
    pub fn guarded(
        mut self,
        policy: &rd_http::AddressPolicy,
        custom_ca_pem: &[Vec<u8>],
    ) -> Result<Self> {
        self.gateway = Some(match &self.proxy {
            Some(proxy) => proxy.gateway(policy.clone(), custom_ca_pem)?,
            // What the tool would have read from the environment it inherits.
            None => rd_http::ToolGateway::start(
                policy.clone(),
                rd_http::GatewayRoute::Environment(Box::new(rd_http::EnvironmentProxy::from_env())),
            )?,
        });
        Ok(self)
    }

    /// Whether the run has an address rule: what the tool cannot send through an HTTP proxy
    /// would pass by it, and has to be left out.
    #[must_use]
    pub const fn is_guarded(&self) -> bool {
        self.gateway.is_some()
    }

    /// The proxy the run's connections leave through, gateway or not.
    #[must_use]
    pub const fn proxy(&self) -> Option<&ToolProxy> {
        self.proxy.as_ref()
    }

    /// The value for the tool's own proxy option, see [`ToolProxy::argument`]; none for a
    /// gateway, whose address holds a password.
    #[must_use]
    pub fn proxy_argument(&self) -> Option<&str> {
        if self.is_guarded() {
            return None;
        }
        self.proxy.as_ref().and_then(ToolProxy::argument)
    }

    /// Whether the proxy has to reach the tool through its environment alone.
    #[must_use]
    pub fn proxy_in_environment_only(&self) -> bool {
        self.is_guarded() || self.proxy.as_ref().is_some_and(ToolProxy::has_credentials)
    }

    /// The CA file the tool is to trust, when a custom CA is configured.
    #[must_use]
    pub fn trust_bundle(&self) -> Option<&Path> {
        self.trust_bundle.as_deref()
    }

    /// Sets the child's proxy and CA variables; nothing at all for [`Self::direct`].
    ///
    /// Set on the command before it is spawned, so `rd_files::restrict_environment` keeps them
    /// on top of what it passes through from the service.
    pub fn apply(&self, command: &mut tokio::process::Command) {
        let proxy = match &self.gateway {
            Some(gateway) => Some(gateway.address().expose_secret()),
            None => self.proxy.as_ref().map(ToolProxy::environment_value),
        };
        if let Some(proxy) = proxy {
            for name in PROXY_VARIABLES {
                command.env(name, proxy);
            }
            for name in NO_PROXY_VARIABLES {
                command.env_remove(name);
            }
        }
        if let Some(bundle) = self.trust_bundle() {
            for name in TRUST_VARIABLES {
                command.env(name, bundle);
            }
        }
    }

    /// Why the network ended a run of `tool` that failed with `stderr`: an address the run's
    /// rule refuses, what the gateway's proxy answered, or a proxy the tool cannot use. `None`
    /// when the network had no part in it. Not for a tool that succeeded: it did without.
    #[must_use]
    pub fn failure(&self, tool: &str, stderr: &str) -> Option<Failure> {
        self.gateway
            .as_ref()
            .and_then(|gateway| gateway.failure(crate::worker::internal_address))
            .or_else(|| self.unsupported_proxy(tool, stderr))
    }

    /// The failure for a tool that said it cannot use this proxy, `None` when its output says
    /// nothing of the kind or no proxy was set. The tool stopped rather than going direct; the
    /// failure says why, instead of a generic tool error.
    #[must_use]
    pub fn unsupported_proxy(&self, tool: &str, stderr: &str) -> Option<Failure> {
        let proxy = self.proxy.as_ref()?;
        let lower = stderr.to_ascii_lowercase();
        UNSUPPORTED_PROXY_MARKERS
            .iter()
            .any(|marker| lower.contains(marker))
            .then(|| unsupported_by_tool(tool, proxy.kind()))
    }
}

/// `proxy.unsupported_by_tool`: the tool cannot use this kind of proxy, and was not let go
/// without it.
#[must_use]
pub fn unsupported_by_tool(tool: &str, kind: ProxyKind) -> Failure {
    let kind = match kind {
        ProxyKind::Http => "HTTP",
        ProxyKind::Https => "HTTPS",
        ProxyKind::Socks5 => "SOCKS5",
    };
    Failure::coded(
        FailureKind::Unsupported,
        "proxy.unsupported_by_tool",
        format!("{tool} cannot use a {kind} proxy; the download was not started without it"),
    )
    .with_param("tool", tool)
    .with_param("kind", kind)
}

/// `proxy.auth_failed`: the proxy answered the tool's request with 407, it refused the
/// profile's user name or password; `None` when `output` says nothing of the kind
/// (RD-1240-28, RD-1240-29).
///
/// Read before a tool's own sign-in and its retryable fallback: "Proxy Authentication
/// Required" says "authentication" too, and a retry in two minutes only meets the same
/// refusal. Matched are the reason phrase (urllib3's and Python's "Tunnel connection failed:
/// 407 Proxy Authentication Required", an `HTTP Error 407`) and a bare 407 next to "proxy" or
/// "tunnel" (curl's "CONNECT tunnel failed, response 407").
#[must_use]
pub fn proxy_auth_failed(output: &str) -> Option<Failure> {
    let lower = output.to_ascii_lowercase();
    let refused = lower.contains("proxy authentication required")
        || (says_407(&lower) && (lower.contains("proxy") || lower.contains("tunnel")));
    refused.then(|| {
        Failure::coded(
            FailureKind::Permanent,
            "proxy.auth_failed",
            "The proxy refused the sign-in (407); check the user name and password in the proxy \
             profile",
        )
    })
}

/// Whether `text` carries 407 as a number of its own, not inside an id or a longer number.
fn says_407(text: &str) -> bool {
    let is_word = |character: Option<char>| character.is_some_and(char::is_alphanumeric);
    text.match_indices("407").any(|(start, _)| {
        !is_word(text[..start].chars().next_back()) && !is_word(text[start + 3..].chars().next())
    })
}

/// `proxy.unavailable`: the file's proxy could not be resolved, so its tool was not started.
fn proxy_unavailable(error: &anyhow::Error) -> Failure {
    let reason = rd_core::redact_text(&format!("{error:#}"));
    Failure::coded(
        FailureKind::Permanent,
        "proxy.unavailable",
        format!(
            "The proxy for this download cannot be used, so the download was not started \
             without it: {reason}"
        ),
    )
    .with_param("reason", reason)
}

/// `proxy.check_unavailable`: the proxy for a request that belongs to no download could not be
/// resolved, so the request was not made (RD-1240-22).
fn check_proxy_unavailable(error: &anyhow::Error) -> Failure {
    let reason = rd_core::redact_text(&format!("{error:#}"));
    Failure::coded(
        FailureKind::Permanent,
        "proxy.check_unavailable",
        format!("The proxy cannot be used, so the check was not made without it: {reason}"),
    )
    .with_param("reason", reason)
}

/// Resolves the network a tool run is started with.
///
/// Built once at start-up from the handles the scheduler is built from, because the runners
/// are registered with the scheduler before it exists.
#[derive(Clone)]
pub struct ToolNetworkSource {
    database: rd_db::Database,
    secrets: rd_secrets::SecretStore,
    defaults: rd_http::SharedNetworkDefaults,
}

impl ToolNetworkSource {
    #[must_use]
    pub fn new(
        database: rd_db::Database,
        secrets: rd_secrets::SecretStore,
        defaults: rd_http::SharedNetworkDefaults,
    ) -> Self {
        Self {
            database,
            secrets,
            defaults,
        }
    }

    /// The network for `file`, or the failure that ends its run before the tool starts. Under
    /// `guard`, the run's address rule, the tool goes through a gateway.
    pub async fn for_file(
        &self,
        file: &DownloadFile,
        guard: Option<&rd_http::AddressPolicy>,
    ) -> Result<ToolNetwork, Failure> {
        let network = async {
            self.under_rule(
                self.resolve(file.account_id, file.proxy_profile_id, &file.source)
                    .await?,
                guard,
            )
            .await
        };
        network.await.map_err(|error| proxy_unavailable(&error))
    }

    /// The network for a request that belongs to no download (RD-1240-22): the LinkGrabber's
    /// media probe and the channel monitor. A candidate, a subscription and a channel carry
    /// neither a profile nor an account, so it is the global profile, as for the HTTP online
    /// check; without one, no proxy. `guard` as in [`Self::for_file`].
    pub async fn for_request(
        &self,
        url: &Url,
        guard: Option<&rd_http::AddressPolicy>,
    ) -> Result<ToolNetwork, Failure> {
        let network = async {
            self.under_rule(self.resolve(None, None, url).await?, guard)
                .await
        };
        network
            .await
            .map_err(|error| check_proxy_unavailable(&error))
    }

    async fn under_rule(
        &self,
        network: ToolNetwork,
        guard: Option<&rd_http::AddressPolicy>,
    ) -> Result<ToolNetwork> {
        match guard {
            Some(policy) => {
                let custom_ca_pem = self.defaults.read().await.custom_ca_pem.clone();
                network.guarded(policy, &custom_ca_pem)
            }
            None => Ok(network),
        }
    }

    /// The proxy with the precedence of every transfer (`network_client_config`): the job's
    /// profile, the account's, the global one; plus the custom CA as a file.
    pub async fn resolve(
        &self,
        account_id: Option<AccountId>,
        proxy_profile_id: Option<ProxyProfileId>,
        source: &Url,
    ) -> Result<ToolNetwork> {
        let defaults = self.defaults.read().await.clone();
        let config = self
            .database
            .network_client_config(
                account_id,
                proxy_profile_id,
                defaults.global_proxy_profile_id,
                rd_core::AuthProfileSelection::None,
                source,
            )
            .await?;
        let proxy = match config.proxy {
            Some(profile) => {
                let password = match profile.secret_ref.as_deref() {
                    Some(reference) => Some(
                        self.secrets
                            .get(reference)
                            .await
                            .context("the proxy password cannot be read")?,
                    ),
                    None => None,
                };
                let resolves_names = profile.resolves_names;
                Some(
                    ToolProxy::new(
                        profile.kind,
                        profile.endpoint,
                        profile.username.as_deref(),
                        password.as_ref(),
                    )?
                    .resolving_names(resolves_names),
                )
            }
            None => None,
        };
        Ok(ToolNetwork {
            proxy,
            trust_bundle: trust_bundle(defaults.custom_ca_pem).await,
            gateway: None,
        })
    }
}

/// Writes the platform roots plus the custom CA to a file of its own; `None` without a custom
/// CA. A bundle that cannot be written leaves the tool its own roots, as before RD-1240-08: it
/// costs a site behind the custom CA, never a connection past the proxy.
async fn trust_bundle(custom_ca_pem: Vec<Vec<u8>>) -> Option<tempfile::TempPath> {
    if custom_ca_pem.is_empty() {
        return None;
    }
    let written = tokio::task::spawn_blocking(move || -> Result<Option<tempfile::TempPath>> {
        let Some(bundle) = rd_http::tool_trust_bundle(&custom_ca_pem)? else {
            return Ok(None);
        };
        let mut file = tempfile::Builder::new()
            .prefix("rdownloader-ca-")
            .suffix(".pem")
            .tempfile()
            .context("create the CA bundle file")?;
        std::io::Write::write_all(&mut file, bundle.as_bytes()).context("write the CA bundle")?;
        Ok(Some(file.into_temp_path()))
    })
    .await;
    match written {
        Ok(Ok(bundle)) => bundle,
        Ok(Err(error)) => {
            tracing::warn!(
                error = %format!("{error:#}"),
                "the CA bundle for a download tool could not be written"
            );
            None
        }
        Err(error) => {
            tracing::warn!(%error, "the CA bundle for a download tool could not be written");
            None
        }
    }
}

#[cfg(test)]
#[path = "tool_network_tests.rs"]
mod tests;
