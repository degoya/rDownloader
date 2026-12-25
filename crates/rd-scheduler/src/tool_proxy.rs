//! The proxy a download tool is started with, credentials kept apart (RD-1240-08).

use std::fmt::Write as _;

use anyhow::{Context, Result};
use rd_core::ProxyKind;
use secrecy::{ExposeSecret, SecretString};
use url::Url;

/// The proxy one tool run goes through.
#[derive(Clone)]
pub struct ToolProxy {
    kind: ProxyKind,
    /// The profile's endpoint, without credentials: safe for an argument list and a log line.
    endpoint: Url,
    /// The endpoint with the profile's credentials, when it has any.
    credentialed: Option<SecretString>,
    /// The same credentials undecoded, for a client of the service's own (RD-1240-22).
    basic_auth: Option<(String, SecretString)>,
    /// Whether the proxy resolves target names itself (RD-1320-07); only a client of the
    /// service's own under an address rule asks.
    resolves_names: bool,
}

impl std::fmt::Debug for ToolProxy {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ToolProxy")
            .field("kind", &self.kind)
            .field("endpoint", &self.endpoint.as_str())
            .field("has_credentials", &self.credentialed.is_some())
            .finish()
    }
}

impl ToolProxy {
    /// A proxy at `endpoint`, signed in as `username` with `password` when the profile has them.
    pub fn new(
        kind: ProxyKind,
        mut endpoint: Url,
        username: Option<&str>,
        password: Option<&SecretString>,
    ) -> Result<Self> {
        // A stored profile never has userinfo in its endpoint; the API refuses one
        // (`proxy.credentials_in_url`). Stripped anyway, so nothing below can leak it.
        let _ = endpoint.set_password(None);
        let _ = endpoint.set_username("");
        let credentialed = match (username, password) {
            (None, None) => None,
            (username, password) => {
                let mut url = endpoint.clone();
                url.set_username(&userinfo_encode(username.unwrap_or_default()))
                    .ok()
                    .context("proxy endpoint cannot carry a user name")?;
                if let Some(password) = password {
                    url.set_password(Some(&userinfo_encode(password.expose_secret())))
                        .ok()
                        .context("proxy endpoint cannot carry a password")?;
                }
                Some(SecretString::from(url.to_string()))
            }
        };
        let basic_auth = credentialed.is_some().then(|| {
            (
                username.unwrap_or_default().to_owned(),
                password
                    .cloned()
                    .unwrap_or_else(|| SecretString::from(String::new())),
            )
        });
        Ok(Self {
            kind,
            endpoint,
            credentialed,
            basic_auth,
            resolves_names: false,
        })
    }

    /// The same proxy, resolving target names itself when the profile says so (RD-1320-07).
    #[must_use]
    pub fn resolving_names(mut self, resolves_names: bool) -> Self {
        self.resolves_names = resolves_names;
        self
    }

    /// Gives a `reqwest` client of the service's own this proxy, under the address rule
    /// `guard` when there is one: the rule every guarded request keeps behind a proxy
    /// (`rd_http::with_proxy`, RD-1320-07).
    pub fn route(
        &self,
        builder: reqwest::ClientBuilder,
        guard: Option<&rd_http::AddressPolicy>,
        custom_ca_pem: &[Vec<u8>],
    ) -> Result<reqwest::ClientBuilder> {
        let credentials = self.credentials();
        rd_http::with_proxy(
            builder,
            &self.endpoint,
            credentials.as_ref(),
            guard,
            rd_http::NameResolution::resolving_at_proxy(self.resolves_names),
            custom_ca_pem,
        )
    }

    /// The gateway of one tool run under `policy`, reaching what it admits through this proxy
    /// (RD-1670-01).
    pub(crate) fn gateway(
        &self,
        policy: rd_http::AddressPolicy,
        custom_ca_pem: &[Vec<u8>],
    ) -> Result<rd_http::ToolGateway> {
        let credentials = self.credentials();
        rd_http::ToolGateway::start(
            policy,
            rd_http::GatewayRoute::Profile {
                endpoint: &self.endpoint,
                credentials: credentials.as_ref(),
                resolution: rd_http::NameResolution::resolving_at_proxy(self.resolves_names),
                custom_ca_pem,
            },
        )
    }

    fn credentials(&self) -> Option<rd_http::ProxyCredentials> {
        self.basic_auth
            .as_ref()
            .map(|(username, password)| rd_http::ProxyCredentials {
                username: username.clone(),
                password: password.clone(),
            })
    }

    #[must_use]
    pub const fn kind(&self) -> ProxyKind {
        self.kind
    }

    /// The endpoint without credentials.
    #[must_use]
    pub const fn endpoint(&self) -> &Url {
        &self.endpoint
    }

    #[must_use]
    pub const fn has_credentials(&self) -> bool {
        self.credentialed.is_some()
    }

    /// The value for the tool's own proxy option; `None` when the profile has credentials,
    /// which go through the environment only.
    #[must_use]
    pub fn argument(&self) -> Option<&str> {
        self.credentialed.is_none().then(|| self.endpoint.as_str())
    }

    /// The value the proxy variables carry, credentials included.
    pub(crate) fn environment_value(&self) -> &str {
        self.credentialed
            .as_ref()
            .map_or(self.endpoint.as_str(), |url| url.expose_secret())
    }
}

/// Percent-encodes everything but the unreserved characters, so a `+`, `:` or `@` in a user
/// name or password reaches the tool as itself: Python decodes the userinfo with `unquote`,
/// and yt-dlp's SOCKS path even with `unquote_plus`.
fn userinfo_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}
