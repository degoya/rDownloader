//! Applies the plugin trust stored in the database to a verifier: the keys confirmed on first
//! use, and the packages and keys withdrawn since. The service at its start and `rdownloader
//! plugin install` share it, so both judge a package alike (RD-1650-21).

use rd_db::{PluginDigestRevocation, PluginTrustedKey, PluginWithdrawnKey};
use rd_plugin_host::PluginVerifier;

/// Trusts every confirmed key, so third-party plugins verify.
pub(crate) fn trust_keys(verifier: &PluginVerifier, keys: Vec<PluginTrustedKey>) {
    for key in keys {
        match verifier.add_key_base64(key.key_id.clone(), &key.public_key) {
            Ok(true) => {}
            Ok(false) => tracing::warn!(
                key_id = %key.key_id,
                "skipping a confirmed plugin signing key under the id of another trusted one"
            ),
            Err(error) => tracing::warn!(
                key_id = %key.key_id,
                error = %error,
                "skipping unreadable confirmed plugin signing key"
            ),
        }
    }
}

/// Refuses every withdrawn package. A row that cannot be read costs that one withdrawal and is
/// said out loud.
pub(crate) fn withdraw_digests(
    verifier: &PluginVerifier,
    revocations: Vec<PluginDigestRevocation>,
) {
    let mut digests = Vec::with_capacity(revocations.len());
    for revocation in revocations {
        match rd_plugin_host::parse_package_digest(&revocation.digest) {
            Ok(digest) => digests.push(digest),
            Err(error) => tracing::warn!(
                digest = %revocation.digest,
                error = %error,
                "skipping an unreadable withdrawn plugin package"
            ),
        }
    }
    // One call: it replaces the set rather than adding to it.
    if let Err(error) = verifier.set_revoked_package_digests(digests) {
        tracing::warn!(error = %error, "could not apply the withdrawn plugin packages");
    }
}

/// Refuses every package signed by a key a repository index withdrew (RD-140-01).
pub(crate) fn withdraw_keys(verifier: &PluginVerifier, keys: Vec<PluginWithdrawnKey>) {
    if let Err(error) = verifier.set_withdrawn_keys(keys.into_iter().map(|key| key.fingerprint)) {
        tracing::warn!(error = %error, "could not apply the withdrawn plugin signing keys");
    }
}
