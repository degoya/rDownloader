//! The account credential a **transfer** carries, as opposed to a resolver's API call.
//!
//! A resolver reaches its provider through markers the host expands; the bytes are fetched by
//! the download engine, which runs no plugin code and so needs the decision made for it. Three
//! shapes exist. An OAuth provider's access token rides as `Bearer` (RD-106-04). A provider
//! whose row declares `transfer_auth = "basic"` gets `Basic base64(username:secret)`
//! (RD-120-38) -- Seedr, whose file addresses answer HTTP Basic and nothing else, and
//! Pixeldrain, whose API key is a Basic password under an empty user name. A provider whose
//! row declares `transfer_auth = { username_param = "…", secret_param = "…" }` gets the pair
//! appended to the request URL's query -- premium.to, whose download endpoint authenticates
//! that way and offers no header form.
//!
//! All are held to one gate: only over TLS, and only to an exact host the credential's own
//! slot lists under `secret_domains`, checked against the address the transfer actually goes
//! to. The caller asks again for every address it sends to, which is what keeps a redirect to
//! a foreign host from inheriting the header or the query parameters.

use rd_core::{Failure, FailureKind};
use rd_provider_registry::{CredentialKind, ProviderSpec, TransferAuth};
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
    rd_provider_registry::by_slug(provider).is_some_and(|spec| {
        bearer_allowed(&spec, target)
            || basic_allowed(&spec, target)
            || query_allowed(&spec, target)
    })
}

/// Whether a `transfer_auth = { username_param, secret_param }` row would carry the account's
/// credential to `target`: the TLS and exact-host gate alone, without opening the vault, so the
/// scheduler can decide whether it needs the secret at all.
#[must_use]
pub fn provider_download_uses_query(provider: &str, target: &Url) -> bool {
    rd_provider_registry::by_slug(provider).is_some_and(|spec| query_allowed(&spec, target))
}

/// The query parameters a transfer to `target` carries for an account of `provider`, in the
/// order they are appended, or `None` when this row's transfer auth is not query-shaped or its
/// gate refuses `target`.
///
/// The user name is left out when the account has none and the row does not require one (an
/// API-key-only provider that authenticates by one query parameter). A required name that is
/// missing is `plugin.username_missing`, exactly as on the Basic path: half a credential is
/// never sent.
///
/// # Errors
///
/// Only when the row requires a user name and the account has none.
pub fn provider_download_query(
    provider: &str,
    target: &Url,
    username: Option<&str>,
    secret: &str,
) -> Result<Option<Vec<(String, String)>>, Failure> {
    let Some(spec) = rd_provider_registry::by_slug(provider) else {
        return Ok(None);
    };
    download_query(&spec, target, username, secret)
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
    spec.transfer_auth == TransferAuth::Basic && credential_may_ride(spec, target)
}

/// Whether a query-parameter row may carry the credential to `target`: the same TLS and
/// exact-host gate as Basic, applied to the one slot the person fills.
pub(super) fn query_allowed(spec: &ProviderSpec, target: &Url) -> bool {
    matches!(spec.transfer_auth, TransferAuth::Query { .. }) && credential_may_ride(spec, target)
}

/// The gate both typed-credential shapes share: TLS, a credential kind whose secret is the
/// person's own, and an exact host named by that credential's slot.
fn credential_may_ride(spec: &ProviderSpec, target: &Url) -> bool {
    if target.scheme() != "https" {
        return false;
    }
    let Some(host) = target.host_str() else {
        return false;
    };
    matches!(
        spec.credentials,
        CredentialKind::ApiKey | CredentialKind::UsernamePassword
    ) && spec
        .person_secret_slot()
        .is_some_and(|slot| slot.domains.iter().any(|domain| domain == host))
}

/// The decision for a query-parameter row, apart from the lookup so it can be driven without
/// the process-wide provider table.
pub(super) fn download_query(
    spec: &ProviderSpec,
    target: &Url,
    username: Option<&str>,
    secret: &str,
) -> Result<Option<Vec<(String, String)>>, Failure> {
    let TransferAuth::Query {
        username_param,
        secret_param,
    } = &spec.transfer_auth
    else {
        return Ok(None);
    };
    if !query_allowed(spec, target) {
        return Ok(None);
    }
    let mut params = Vec::with_capacity(2);
    match username.filter(|name| !name.is_empty()) {
        Some(name) => params.push((username_param.clone(), name.to_owned())),
        None if spec.username_required => {
            return Err(Failure::coded(
                FailureKind::AuthRequired,
                "plugin.username_missing",
                "Account username is missing",
            ));
        }
        None => {}
    }
    params.push((secret_param.clone(), secret.to_owned()));
    Ok(Some(params))
}

#[cfg(test)]
mod tests;
