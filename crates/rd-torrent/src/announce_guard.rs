//! Which addresses the engine's announces reach, and how much of an answer it takes
//! (RD-1620-15).
//!
//! `tracker_reach.rs` leaves the trackers on the own network out of the list the engine gets.
//! That judges a name as it answers then. The announce itself comes later, resolves the name
//! again and follows redirects, so it is judged once more where the connection is made: by the
//! client's resolver, by its redirect policy, and by the address a UDP announce is sent to. The
//! engine makes its own requests; the hook for this is ours, in
//! `crates/vendor/librqbit-tracker-comms` (`PATCHES.md` there).

use std::sync::Arc;

use anyhow::{Context, Result};
use librqbit_tracker_comms::{AnnounceGuard, DEFAULT_MAX_BYTES, DEFAULT_TIMEOUT};
use rd_http::AddressPolicy;

use crate::session::SessionConfig;

/// Redirects followed; a tracker that moved needs one, `http` to `https` another.
const MAX_REDIRECTS: usize = 5;

/// The names under which the environment gives every HTTP client a proxy.
const PROXY_VARIABLES: [&str; 6] = [
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
];

/// The rules for a session with `config`, whose announces name themselves `user_agent`.
pub(crate) fn for_session(config: &SessionConfig, user_agent: &str) -> Result<AnnounceGuard> {
    let policy = (!config.local_trackers).then(|| AddressPolicy::new(false));
    guard(config, user_agent, policy)
}

/// `policy` is what an announce may reach; `None` for every address.
fn guard(
    config: &SessionConfig,
    user_agent: &str,
    policy: Option<AddressPolicy>,
) -> Result<AnnounceGuard> {
    let mut builder =
        rd_http::client_builder(rd_http::ClientPurpose::Service).user_agent(user_agent);
    // The way out is the one librqbit gives its own client.
    let mut proxied = PROXY_VARIABLES
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()));
    if let Some(proxy) = &config.proxy_url {
        builder = builder.proxy(reqwest::Proxy::all(proxy).context("tracker proxy")?);
        proxied = true;
    }
    #[cfg(not(windows))]
    if config.proxy_url.is_none()
        && let Some(interface) = &config.bind_interface
    {
        builder = builder.interface(interface);
    }
    if let Some(policy) = policy.clone() {
        if !proxied {
            // Behind a proxy the only name resolved here is the proxy's own, which may well be
            // on the own network; the tracker's name is then the proxy's to look up.
            builder = builder.dns_resolver(rd_http::GuardedResolver::system(policy.clone()));
        }
        builder = builder.redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() > MAX_REDIRECTS {
                return attempt.error("the tracker redirects too often");
            }
            if crate::tracker_reach::is_local_url(attempt.url()) {
                return attempt.error("the tracker redirects to the own network");
            }
            match policy.hop_refusal(attempt.url()) {
                Some(refusal) => attempt.error(refusal),
                None => attempt.follow(),
            }
        }));
    } else {
        builder = builder.redirect(reqwest::redirect::Policy::limited(MAX_REDIRECTS));
    }
    Ok(AnnounceGuard {
        http_client: builder.build().context("build the announce client")?,
        may_ask: Arc::new(move |address| {
            policy.as_ref().is_none_or(|policy| policy.permits(address))
        }),
        timeout: DEFAULT_TIMEOUT,
        max_bytes: DEFAULT_MAX_BYTES,
    })
}

#[cfg(test)]
#[path = "announce_guard_tests.rs"]
mod tests;
