//! What a manifest that puts the account's credential on the transfer has to state
//! (`transfer_auth`, `transfer_query`).

use anyhow::{Result, bail};

use super::super::{
    CredentialKindManifest, ProviderManifest, SecretFilledByManifest, SecretSlotManifest,
    TransferAuthManifest, TransferQueryManifest,
};

/// The longest parameter name `transfer_query` may state.
const MAX_PARAMETER_CHARS: usize = 64;

/// The transfer's credential needs one typed secret with the hosts it goes to.
pub(super) fn validate_transfer_auth(
    provider: &ProviderManifest,
    slots: &[SecretSlotManifest],
) -> Result<()> {
    match (provider.transfer_auth, &provider.transfer_query) {
        (TransferAuthManifest::Query, Some(names)) => validate_query(provider, slots, names),
        (TransferAuthManifest::Query, None) => {
            bail!("provider.transfer_auth = \"query\" requires provider.transfer_query")
        }
        (_, Some(_)) => {
            bail!("provider.transfer_query requires provider.transfer_auth = \"query\"")
        }
        (TransferAuthManifest::Basic, None) => validate_typed_secret(provider, slots, "basic"),
        (TransferAuthManifest::None, None) => Ok(()),
    }
}

/// A credential on the transfer is built from exactly one secret the person typed, and it goes
/// to exactly the hosts that secret's slot names (RD-120-38). So it needs one slot, with hosts,
/// of a kind whose secret *is* that credential: not a token a flow obtained, not a cookie jar,
/// not one of two modes the engine would have to choose between.
fn validate_typed_secret(
    provider: &ProviderManifest,
    slots: &[SecretSlotManifest],
    value: &str,
) -> Result<()> {
    if !matches!(
        provider.credentials,
        CredentialKindManifest::ApiKey | CredentialKindManifest::UsernamePassword
    ) {
        bail!(
            "provider.transfer_auth = \"{value}\" requires credentials = \"api_key\" or \"username_password\""
        );
    }
    match slots {
        [slot] if !slot.domains.is_empty() => Ok(()),
        _ => bail!(
            "provider.transfer_auth = \"{value}\" requires one secret_reference with secret_domains"
        ),
    }
}

/// Two parameters carry two values, so the account has to have both, the hosts are exact and
/// the names are plain and tell the two apart (RD-1630-08).
fn validate_query(
    provider: &ProviderManifest,
    slots: &[SecretSlotManifest],
    names: &TransferQueryManifest,
) -> Result<()> {
    validate_typed_secret(provider, slots, "query")?;
    if !provider.username_required {
        bail!("provider.transfer_auth = \"query\" requires username_required = true");
    }
    if slots.iter().any(|slot| {
        slot.filled_by != SecretFilledByManifest::Person
            || slot.domains.iter().any(|domain| domain.contains('*'))
    }) {
        bail!(
            "provider.transfer_auth = \"query\" requires a secret the person enters, with exact secret_domains"
        );
    }
    for (field, name) in [("username", &names.username), ("secret", &names.secret)] {
        let plain = name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'));
        if name.is_empty() || name.len() > MAX_PARAMETER_CHARS || !plain {
            bail!(
                "provider.transfer_query.{field} must be 1 to {MAX_PARAMETER_CHARS} letters, digits, `_` or `-`"
            );
        }
    }
    // Servers differ in whether a parameter's case counts, so names that differ in it alone
    // do not tell the two values apart everywhere.
    if names.username.eq_ignore_ascii_case(&names.secret) {
        bail!("provider.transfer_query names the same parameter twice");
    }
    Ok(())
}
