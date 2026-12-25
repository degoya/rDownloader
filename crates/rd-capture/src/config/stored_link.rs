//! A token and the address it was stored for, as the one value a store keeps (RD-1680-03).
//!
//! The keyring and the token file take a value as a whole or not at all, so address and token
//! always belong together, whatever interrupts the storing of a link. `capture.json` names the same
//! address for the parts of the agent that read no token. A link stored by 1.67 or earlier is the
//! bare token; its address is the one in `capture.json`.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Deserialize, Serialize)]
pub(super) struct StoredLink {
    pub(super) token: String,
    /// `None` for a bare token.
    pub(super) service: Option<Url>,
}

/// The value a store keeps for `token` at `service`.
pub(super) fn encode(service: &Url, token: &str) -> Result<String> {
    Ok(serde_json::to_string(&StoredLink {
        token: token.trim().to_owned(),
        service: Some(service.clone()),
    })?)
}

/// What a store kept; `None` when it cannot be used.
pub(super) fn decode(value: &str) -> Option<StoredLink> {
    let value = value.trim();
    // No token begins like this.
    if !value.starts_with('{') {
        return Some(StoredLink {
            token: value.to_owned(),
            service: None,
        });
    }
    // Not the parser's own words: they may quote the value.
    let usable = serde_json::from_str::<StoredLink>(value)
        .ok()
        .filter(|link| !link.token.is_empty())
        .filter(|link| {
            link.service
                .as_ref()
                .is_some_and(|service| matches!(service.scheme(), "http" | "https"))
        });
    if usable.is_none() {
        tracing::warn!("the stored capture token cannot be used; link the agent again");
    }
    usable
}
