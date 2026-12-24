//! The address a stored credential belongs to, and the one rule for an edit that changes it
//! (RD-1650-08).
//!
//! A password, a key or a token is entered for one destination. An edit that leaves it out keeps
//! the stored one while it names the same destination; an edit that names another one carries the
//! credential again, or says that it goes. What counts as the destination differs per kind of row
//! and is decided by its handler; that two addresses are the same is decided here alone, so
//! accounts, servers, subscriptions, indexers, profiles, proxies and notification targets agree.
//!
//! The comparison is on the strict side: another scheme in either direction, another port and
//! another host are another address. Another spelling is not: letter case, a trailing dot, a
//! default port written out, an IPv6 address in long form or without brackets.

use url::{Host, Url};

use crate::ApiError;

/// The one code of the rule, for every kind of row; the `field` parameter names the credential.
pub const ADDRESS_CHANGED: &str = "credentials.address_changed";

/// Where a credential is sent. Two values are equal when they name the same place.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CredentialAddress {
    /// A server: how it is spoken to, its host and its port, all in one spelling.
    Server {
        scheme: String,
        host: String,
        port: Option<u16>,
    },
    /// A place that is no server address, such as a provider or a script, by its name.
    Named(String),
}

impl CredentialAddress {
    /// The server of a URL; its path and query are not part of it.
    #[must_use]
    pub fn from_url(url: &Url) -> Self {
        match url.host_str() {
            Some(host) => Self::server(url.scheme(), host, url.port_or_known_default()),
            None => Self::Named(url.as_str().to_owned()),
        }
    }

    /// A server whose parts are stored apart. `scheme` is whatever says how the connection is
    /// made: a protocol, or how it is encrypted.
    #[must_use]
    pub fn server(scheme: &str, host: &str, port: Option<u16>) -> Self {
        Self::Server {
            scheme: scheme.to_ascii_lowercase(),
            host: normalized_host(host),
            port,
        }
    }

    /// The server of an address written as an `http` or `https` URL; `None` for other text.
    #[must_use]
    pub fn from_web_address(text: &str) -> Option<Self> {
        let url = Url::parse(text.trim()).ok()?;
        matches!(url.scheme(), "http" | "https").then(|| Self::from_url(&url))
    }

    /// A place known by a name, compared without letter case.
    #[must_use]
    pub fn named(name: &str) -> Self {
        Self::Named(name.trim().to_ascii_lowercase())
    }
}

/// One spelling for every way to write a host.
fn normalized_host(host: &str) -> String {
    let host = host.trim().trim_end_matches('.');
    let bare = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(address) = bare.parse::<std::net::Ipv6Addr>() {
        return format!("[{address}]");
    }
    Host::parse(host).map_or_else(|_| host.to_ascii_lowercase(), |host| host.to_string())
}

/// One credential of the row an edit changes.
#[derive(Clone, Copy, Debug)]
pub struct EditedCredential {
    /// The request field it is entered in.
    pub field: &'static str,
    /// Whether the row holds one.
    pub stored: bool,
    /// Whether the edit answers for it: carries a new one, or removes the stored one.
    pub answered: bool,
}

/// Refuses an edit that changes the address of a row and leaves out a credential stored for the
/// old one. Called before a new credential goes into the vault, so a refusal leaves nothing there.
pub fn require_credentials(moved: bool, credentials: &[EditedCredential]) -> Result<(), ApiError> {
    let missing = credentials
        .iter()
        .find(|credential| moved && credential.stored && !credential.answered);
    match missing {
        None => Ok(()),
        Some(credential) => Err(ApiError::bad_request(
            ADDRESS_CHANGED,
            "The address changed: enter the credential again, it is kept only for the address \
             it was entered for",
        )
        .with_param("field", credential.field)),
    }
}

#[cfg(test)]
mod tests {
    use super::{CredentialAddress, EditedCredential, require_credentials};

    fn url(value: &str) -> CredentialAddress {
        CredentialAddress::from_url(&url::Url::parse(value).expect("url"))
    }

    #[test]
    fn another_spelling_is_the_same_address() {
        for (left, right) in [
            ("https://api.example/v1", "https://API.Example/v2?q=1#x"),
            ("https://api.example", "https://api.example:443/"),
            ("http://api.example:80", "http://api.example"),
            ("https://api.example.", "https://api.example"),
            (
                "https://[2001:db8::1]",
                "https://[2001:0DB8:0:0:0:0:0:1]:443",
            ),
            (
                "https://m\u{fc}nchen.example",
                "https://xn--mnchen-3ya.example",
            ),
            (
                "socks5://Proxy.example:1080",
                "socks5://proxy.example.:1080",
            ),
        ] {
            assert_eq!(url(left), url(right), "{left} {right}");
        }
        for (left, right) in [
            ("News.Example.", "news.example"),
            ("2001:db8::1", "[2001:DB8:0::1]"),
            (" 192.0.2.1 ", "192.0.2.1"),
        ] {
            assert_eq!(
                CredentialAddress::server("tls", left, Some(563)),
                CredentialAddress::server("TLS", right, Some(563)),
                "{left} {right}"
            );
        }
        assert_eq!(
            CredentialAddress::named(" Provider"),
            CredentialAddress::named("provider")
        );
    }

    #[test]
    fn another_scheme_host_or_port_is_another_address() {
        let stored = url("https://api.example/v1");
        for moved in [
            "http://api.example/v1",
            "http://api.example:443/v1",
            "https://api.example:8443/v1",
            "https://api.example.net/v1",
            "https://www.api.example/v1",
            "https://api.example@other.example/v1",
            "https://192.0.2.1/v1",
        ] {
            assert_ne!(stored, url(moved), "{moved}");
        }
        assert_ne!(url("http://api.example"), url("https://api.example"));
        assert_ne!(url("https://[2001:db8::1]"), url("https://[2001:db8::2]"));
        assert_ne!(url("https://[::1]"), url("https://127.0.0.1"));
        assert_ne!(url("script:one.sh"), url("script:two.sh"));
    }

    #[test]
    fn only_a_web_address_names_a_server_in_free_text() {
        assert_eq!(CredentialAddress::from_web_address("my-topic"), None);
        assert_eq!(CredentialAddress::from_web_address("-100123:topic"), None);
        assert_eq!(
            CredentialAddress::from_web_address(" HTTPS://Ntfy.example/topic "),
            Some(url("https://ntfy.example"))
        );
    }

    #[test]
    fn a_moved_row_answers_for_every_stored_credential() {
        let credential = |field, stored, answered| EditedCredential {
            field,
            stored,
            answered,
        };
        let kept = [credential("secret", true, false)];
        assert!(require_credentials(false, &kept).is_ok());
        assert!(require_credentials(true, &kept).is_err());
        assert!(require_credentials(true, &[credential("secret", true, true)]).is_ok());
        assert!(require_credentials(true, &[credential("secret", false, false)]).is_ok());
        let one_of_two = [
            credential("secret", true, true),
            credential("cookies", true, false),
        ];
        assert!(require_credentials(true, &one_of_two).is_err());
    }
}
