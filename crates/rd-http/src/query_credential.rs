//! An account's credential that a provider takes as two parameters of the address
//! (`transfer_auth = "query"`, RD-1630-08).
//!
//! A header can be kept apart from an address; a parameter is part of it, and an address goes
//! everywhere: into the row a download is resumed from, into the `Referer` of a redirect, into
//! the text of every error of the HTTP library. So the address with the credential in it exists
//! only in [`send`], from the moment before a request goes out until its answer is there. What
//! `send` hands back, and all this crate returns, logs or stores, is the address without it.
//!
//! [`QueryCredential::admits`] decides for each address a request goes to, each redirect hop
//! included: `https` on its own port, and exactly one of the hosts the provider's manifest
//! named. A redirect anywhere else is followed without the credential. When the provider itself
//! wrote it into that redirect's address, the address is requested as it stands and stays
//! inside this module; when anybody else did, or over `http`, it is not requested at all. An
//! address that another host chose gets none either, whatever host it is on: the probe says so
//! ([`ProbeResult::credential_withheld`]), and what is requested from there on goes out with
//! the credential withheld ([`QueryCredential::after`]).
//!
//! What a server sends back may repeat the credential too. Header values that do are dropped
//! ([`QueryCredential::clean`]), failure texts that do are replaced
//! ([`QueryCredential::scrub`]), and the provider's own error answers are read for their number
//! alone ([`answer`]).

mod answer;
mod send;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD},
};
use secrecy::{ExposeSecret, SecretString};
use url::{Url, form_urlencoded};

use crate::{HttpDownloadError, ProbeResult, engine::network_failure};

pub use answer::CODE_TOO_MANY_CONNECTIONS;
pub(crate) use send::{Answer, send};

/// The shortest value looked for by itself. A shorter one is recognised only under its
/// parameter's name: two or three characters occur in any address.
const SHORTEST_BARE: usize = 5;

/// What a text that repeated the credential becomes.
const WITHHELD: &str = "the request to the provider failed; its text held the account's credential";

/// A user name and a secret, the parameters that carry them, and the hosts they may go to.
#[derive(Clone)]
pub struct QueryCredential {
    hosts: Vec<String>,
    username: (String, String),
    secret: (String, SecretString),
    /// No request carries it, whatever its address; everything else is as before.
    withheld: bool,
    /// Where an address of the provider's led, when that address repeats the credential and may
    /// be known here only. It lives as long as the attempt this value was made for.
    led_to: Arc<Mutex<HashMap<Url, Url>>>,
}

/// Never the values: the engine's own types derive `Debug` and end up in assertions and logs.
impl std::fmt::Debug for QueryCredential {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("QueryCredential")
            .field("hosts", &self.hosts)
            .field("parameters", &[&self.username.0, &self.secret.0])
            .field("withheld", &self.withheld)
            .finish_non_exhaustive()
    }
}

impl QueryCredential {
    /// `username` and `secret` are pairs of the parameter's name and its value; `hosts` are the
    /// exact hosts that may receive them.
    #[must_use]
    pub fn new(
        hosts: Vec<String>,
        username: (String, String),
        secret: (String, SecretString),
    ) -> Self {
        Self {
            hosts,
            username,
            secret,
            withheld: false,
            led_to: Arc::default(),
        }
    }

    fn remember(&self, from: &Url, to: Url) {
        let mut led_to = self.led_to.lock().unwrap_or_else(PoisonError::into_inner);
        led_to.insert(from.clone(), to);
    }

    fn forget(&self, from: &Url) {
        let mut led_to = self.led_to.lock().unwrap_or_else(PoisonError::into_inner);
        led_to.remove(from);
    }

    /// Where `from` led, for a request that may carry the credential: that address is one more
    /// way to carry it.
    fn remembered(&self, from: &Url) -> Option<Url> {
        let led_to = self.led_to.lock().unwrap_or_else(PoisonError::into_inner);
        self.admits(from).then(|| led_to.get(from).cloned())?
    }

    /// The same credential for requests that must not carry it. The answers of the provider's
    /// hosts are still read for a refusal, and texts that repeat the credential replaced.
    #[must_use]
    pub fn withheld(&self) -> Self {
        Self {
            withheld: true,
            ..self.clone()
        }
    }

    /// The credential for the requests to the address `probe` ended at: withheld when a host
    /// it may not go to had a say in that address.
    #[must_use]
    pub fn after(self: &Arc<Self>, probe: &ProbeResult) -> Arc<Self> {
        if probe.credential_withheld {
            Arc::new(self.withheld())
        } else {
            Arc::clone(self)
        }
    }

    /// Whether a request to `target` may carry the credential: `https` on its own port, and one
    /// of the hosts. Another port is another service.
    #[must_use]
    pub fn admits(&self, target: &Url) -> bool {
        !self.withheld
            && target.scheme() == "https"
            && (target.port().is_none() || is_fixture_port(target))
            && self.serves(target)
    }

    /// Whether `target` is on one of the provider's hosts, whatever its scheme and port: what
    /// answers there speaks for the provider, whether or not it was sent the credential.
    pub(crate) fn serves(&self, target: &Url) -> bool {
        target
            .host_str()
            .is_some_and(|host| self.hosts.iter().any(|allowed| allowed == host))
    }

    /// `url` with the credential in it. Called by [`send`] alone.
    fn attach(&self, url: &Url) -> Url {
        let mut credentialed = self.strip(url);
        credentialed
            .query_pairs_mut()
            .append_pair(&self.username.0, &self.username.1)
            .append_pair(&self.secret.0, self.secret.1.expose_secret());
        credentialed
    }

    /// `url` without the two parameters, whatever their value; the rest stays as written.
    pub(crate) fn strip(&self, url: &Url) -> Url {
        let mut bare = url.clone();
        let Some(query) = url.query() else {
            return bare;
        };
        let kept: Vec<&str> = query
            .split('&')
            .filter(|pair| !self.is_ours(pair))
            .collect();
        if kept.len() < query.split('&').count() {
            bare.set_query((!kept.is_empty()).then(|| kept.join("&")).as_deref());
        }
        bare
    }

    fn is_ours(&self, pair: &str) -> bool {
        form_urlencoded::parse(pair.as_bytes())
            .next()
            .is_some_and(|(name, _)| {
                name.eq_ignore_ascii_case(&self.username.0)
                    || name.eq_ignore_ascii_case(&self.secret.0)
            })
    }

    /// Whether `text` repeats the credential, as it is or percent-encoded once or twice: the
    /// secret anywhere, also within anything encoded as base64, `user:secret` for one, and
    /// either value behind its parameter's name. A hash of it is not recognised.
    pub(crate) fn holds(&self, text: &str) -> bool {
        let secret = self.secret.1.expose_secret();
        let pair = format!("{}:{secret}", self.username.1);
        let encoded: Vec<String> = [secret, &pair]
            .into_iter()
            .filter(|value| value.len() >= SHORTEST_BARE)
            .flat_map(within_base64)
            .collect();
        readings(text).iter().any(|reading| {
            (secret.len() >= SHORTEST_BARE && reading.contains(secret))
                || encoded.iter().any(|part| reading.contains(part))
                || named(reading, &self.username.0, &self.username.1)
                || named(reading, &self.secret.0, secret)
        })
    }

    /// Whether an address the credential does not go to repeats it. The user name counts under
    /// any name here, as the whole of a parameter or of a path segment: to a foreign host it is
    /// half of the credential, wherever it stands.
    fn echoed_in(&self, target: &Url) -> bool {
        let username = &self.username.1;
        self.holds(target.as_str())
            || (username.len() >= SHORTEST_BARE
                && (target.query_pairs().any(|(_, value)| value == *username)
                    || target
                        .path_segments()
                        .into_iter()
                        .flatten()
                        .any(|segment| decoded(segment) == *username)))
    }

    /// A probe's result without header values that repeat the credential. They are stored with
    /// the download; its address is already the one without it.
    pub(crate) fn clean(&self, probe: ProbeResult) -> ProbeResult {
        let keep = |value: Option<String>| value.filter(|value| !self.holds(value));
        ProbeResult {
            etag: keep(probe.etag),
            last_modified: keep(probe.last_modified),
            content_disposition: keep(probe.content_disposition),
            content_type: keep(probe.content_type),
            ..probe
        }
    }

    /// What `error` of a request becomes. The library appends the address to its text, and an
    /// error inside another keeps its own copy, which `without_url` does not reach: a text that
    /// still names any address is not passed on.
    pub(crate) fn network(&self, error: reqwest::Error) -> HttpDownloadError {
        self.replace(network_failure(error), |text| text.contains("://"))
    }

    /// `error` with every text that repeats the credential replaced; the kind and the code stay.
    pub(crate) fn scrub(&self, error: HttpDownloadError) -> HttpDownloadError {
        self.replace(error, |_| false)
    }

    fn replace(
        &self,
        error: HttpDownloadError,
        refused: impl Fn(&str) -> bool,
    ) -> HttpDownloadError {
        let refused = |text: &str| refused(text) || self.holds(text);
        match error {
            HttpDownloadError::Failure(mut failure) => {
                if refused(&failure.message) {
                    failure.message = WITHHELD.to_owned();
                }
                for value in failure.params.values_mut() {
                    if refused(value) {
                        *value = WITHHELD.to_owned();
                    }
                }
                HttpDownloadError::Failure(failure)
            }
            HttpDownloadError::Internal(error) if refused(&format!("{error:#}")) => {
                HttpDownloadError::Internal(anyhow::anyhow!(WITHHELD))
            }
            other => other,
        }
    }
}

/// What of `value` stands in every base64 text that encodes it, alone or with anything around
/// it: base64 writes three bytes as four characters, so there is one form for each of the three
/// places `value` can begin at, without the characters it shares with its neighbours. Each in
/// the standard and in the URL-safe alphabet.
fn within_base64(value: &str) -> Vec<String> {
    let mut forms = Vec::with_capacity(6);
    for (before, shared) in [(0, 0), (1, 2), (2, 3)] {
        let mut bytes = vec![0_u8; before];
        bytes.extend_from_slice(value.as_bytes());
        let own = shared..bytes.len() * 8 / 6;
        for encoded in [
            STANDARD_NO_PAD.encode(&bytes),
            URL_SAFE_NO_PAD.encode(&bytes),
        ] {
            forms.extend(encoded.get(own.clone()).map(str::to_owned));
        }
    }
    forms
}

/// The seam of the tests, whose listeners get a free port: one that a fixture opened counts as
/// the port of `https`. Compiled for tests alone; the service has no list to add a port to.
#[cfg(any(test, feature = "test-support"))]
fn is_fixture_port(target: &Url) -> bool {
    target
        .port()
        .is_some_and(crate::test_support::is_fixture_port)
}

#[cfg(not(any(test, feature = "test-support")))]
const fn is_fixture_port(_target: &Url) -> bool {
    false
}

/// `text` as it is and percent-decoded once and twice, with `+` as itself and as a space.
fn readings(text: &str) -> Vec<String> {
    let mut readings = vec![text.to_owned()];
    if text.contains(['%', '+']) {
        for once in [decoded(text), decoded(&text.replace('+', " "))] {
            readings.push(decoded(&once));
            readings.push(once);
        }
    }
    readings
}

/// `text` with every `%XX` replaced by its byte.
fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut plain = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(byte) = bytes.get(at) {
        let encoded = (*byte == b'%')
            .then(|| bytes.get(at + 1..at + 3))
            .flatten()
            .filter(|digits| digits.iter().all(u8::is_ascii_hexdigit))
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        plain.push(encoded.unwrap_or(*byte));
        at += if encoded.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&plain).into_owned()
}

/// Whether `value` stands behind `name` in `text`, as in `name=value` or `"name": "value"`.
fn named(text: &str, name: &str, value: &str) -> bool {
    let word = |character: char| character.is_alphanumeric();
    !value.is_empty()
        && text.match_indices(value).any(|(at, _)| {
            let before = &text[..at];
            let label = before.trim_end_matches(['=', ':', '"', '\'', ' ']);
            let ends = !text[at + value.len()..].starts_with(word);
            let labelled = label.len() < before.len()
                && label.len().checked_sub(name.len()).is_some_and(|start| {
                    label
                        .get(start..)
                        .is_some_and(|tail| tail.eq_ignore_ascii_case(name))
                        && !label[..start].ends_with(word)
                });
            ends && labelled
        })
}

#[cfg(test)]
mod tests;
