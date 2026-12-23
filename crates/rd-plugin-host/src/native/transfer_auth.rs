//! The account credential a **transfer** carries, as opposed to a resolver's API call.
//!
//! A resolver reaches its provider through markers the host expands; the bytes are fetched by
//! the download engine, which runs no plugin code and so needs the decision made for it. Three
//! shapes exist. An OAuth provider's access token rides as `Bearer` (RD-106-04). A provider
//! whose row declares `transfer_auth = "basic"` gets `Basic base64(username:secret)`
//! (RD-120-38) -- Seedr, whose file addresses answer HTTP Basic and nothing else, and
//! Pixeldrain, whose API key is a Basic password under an empty user name. A provider whose row
//! declares `transfer_auth = "query"` gets both values as two parameters of the address
//! (RD-1630-08): that one is not a header but an [`rd_http::QueryCredential`], which adds them
//! to a request as it is sent, so no address outside `rd-http` ever holds them.
//!
//! None of them goes to an address the account's own plugin did not resolve for the download
//! (RD-1640-05); the caller knows that, not this module. Beyond it all are held to one gate: only over TLS, and only to an exact host the credential's own
//! slot lists under `secret_domains`, checked against the address the transfer actually goes
//! to. The caller asks again for every address it sends to, which is what keeps a redirect to
//! a foreign host from inheriting the header; the query credential asks itself, for every hop,
//! and wants the port of `https` on top.

use rd_core::{Failure, FailureKind};
use rd_http::QueryCredential;
use rd_provider_registry::{CredentialKind, ProviderSpec, TransferAuth};
use secrecy::SecretString;
use url::Url;

use super::expand::{basic_credential, bearer_allowed};

/// The `Authorization` value a transfer to `target` carries for an account of `provider`, or
/// `None` when it carries nothing.
///
/// `username` and `secret` are the account's own. The refusals are the ones a resolver's
/// `{{basic:…}}` marker gives, from the same builder: a missing user name where the provider
/// requires one is `plugin.username_missing`, a colon in it `plugin.basic_username_invalid`.
/// Neither carries any part of the credential.
///
/// # Errors
///
/// Only for a Basic provider whose account cannot form the pair; see above.
pub fn provider_download_authorization(
    provider: &str,
    target: &Url,
    username: Option<&str>,
    secret: &str,
) -> Result<Option<String>, Failure> {
    let Some(spec) = rd_provider_registry::by_slug(provider) else {
        return Ok(None);
    };
    download_authorization(&spec, target, username, secret)
}

/// Whether a transfer to `target` carries anything for an account of `provider` at all.
///
/// The gate alone, without a credential in hand, so a caller can decide before it opens the
/// vault. [`provider_download_authorization`] applies the same gate again.
#[must_use]
pub fn provider_download_carries_credential(provider: &str, target: &Url) -> bool {
    rd_provider_registry::by_slug(provider)
        .is_some_and(|spec| bearer_allowed(&spec, target) || basic_allowed(&spec, target))
}

/// Whether `plugin` is the one whose manifest carries the row of `provider`: the plugin its
/// accounts belong to.
#[must_use]
pub fn is_plugin_of_provider(plugin: rd_core::PluginId, provider: &str) -> bool {
    rd_provider_registry::by_slug(provider)
        .and_then(|spec| spec.plugin_id)
        .and_then(|id| id.parse::<rd_core::PluginId>().ok())
        == Some(plugin)
}

/// The decision itself, apart from the lookup so it can be driven without the process-wide
/// provider table.
pub(super) fn download_authorization(
    spec: &ProviderSpec,
    target: &Url,
    username: Option<&str>,
    secret: &str,
) -> Result<Option<String>, Failure> {
    if bearer_allowed(spec, target) {
        return Ok(Some(format!("Bearer {secret}")));
    }
    if !basic_allowed(spec, target) {
        return Ok(None);
    }
    let pair = basic_credential(secret, username, !spec.username_required)?;
    Ok(Some(format!("Basic {pair}")))
}

/// Whether a `transfer_auth = "basic"` provider's credential may be sent to `target`.
///
/// The same gate the Bearer path has, applied to the one slot the person fills: TLS, and an
/// exact host from that slot's `secret_domains`. The kind is checked again although the
/// manifest validation already refuses anything else, because this is the last place before
/// a password leaves the machine.
pub(super) fn basic_allowed(spec: &ProviderSpec, target: &Url) -> bool {
    spec.transfer_auth == TransferAuth::Basic && typed_secret_allowed(spec, target)
}

/// The gate of Basic: TLS, a kind whose secret is the credential, and an exact host of the slot
/// the person fills.
fn typed_secret_allowed(spec: &ProviderSpec, target: &Url) -> bool {
    if target.scheme() != "https" {
        return false;
    }
    let Some(host) = target.host_str() else {
        return false;
    };
    is_typed_kind(spec)
        && spec
            .person_secret_slot()
            .is_some_and(|slot| slot.domains.iter().any(|domain| domain == host))
}

/// Whether the secret the person types is the credential itself.
const fn is_typed_kind(spec: &ProviderSpec) -> bool {
    matches!(
        spec.credentials,
        CredentialKind::ApiKey | CredentialKind::UsernamePassword
    )
}

/// Whether transfers for an account of `provider` carry its credential as parameters of their
/// address (`transfer_auth = "query"`, RD-1630-08).
///
/// Asked before the vault is opened. It says nothing about an address: every request, and every
/// redirect, is judged by [`QueryCredential::admits`].
#[must_use]
pub fn provider_transfers_by_query(provider: &str) -> bool {
    rd_provider_registry::by_slug(provider).is_some_and(|spec| transfers_by_query(&spec))
}

/// The credential the download engine adds to the address of its requests for an account of
/// `provider`, or `None` when its transfers carry none that way.
///
/// It decides for every request and every redirect whether the address may carry it: `https` on
/// its own port, and the hosts of the slot the person fills. It is made for a transfer from any
/// address, because an answer of the provider's hosts is read for a refusal wherever the
/// transfer began.
///
/// # Errors
///
/// `plugin.username_missing` for an account without a user name; it names no part of the
/// credential.
pub fn provider_download_query(
    provider: &str,
    username: Option<&str>,
    secret: SecretString,
) -> Result<Option<QueryCredential>, Failure> {
    let Some(spec) = rd_provider_registry::by_slug(provider) else {
        return Ok(None);
    };
    download_query(&spec, username, secret)
}

/// The decision itself, like [`download_authorization`].
pub(super) fn download_query(
    spec: &ProviderSpec,
    username: Option<&str>,
    secret: SecretString,
) -> Result<Option<QueryCredential>, Failure> {
    let (
        true,
        TransferAuth::Query {
            username: name,
            secret: key,
        },
        Some(slot),
    ) = (
        transfers_by_query(spec),
        &spec.transfer_auth,
        spec.person_secret_slot(),
    )
    else {
        return Ok(None);
    };
    let Some(username) = username.filter(|value| !value.is_empty()) else {
        return Err(Failure::coded(
            FailureKind::AuthRequired,
            "plugin.username_missing",
            "Account username is missing",
        ));
    };
    Ok(Some(QueryCredential::new(
        slot.domains.clone(),
        (name.clone(), username.to_owned()),
        (key.clone(), secret),
    )))
}

/// Whether the row declares it and has a secret that is the credential.
pub(super) fn transfers_by_query(spec: &ProviderSpec) -> bool {
    matches!(spec.transfer_auth, TransferAuth::Query { .. })
        && is_typed_kind(spec)
        && spec.person_secret_slot().is_some()
}

#[cfg(test)]
mod tests;
