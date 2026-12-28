//! The preview of an import, and which stored credentials it removes (RD-1650-19). The import
//! replaces every row that holds one, so a credential stays only where the bundle brings a value
//! for the same place; the sign-in of an account stays while the bundle names that account.

use super::*;
use crate::settings_backup_dto::{
    PreviewSettingsImportRequest, RemovedCredentials, SettingsImportPreviewResponse,
};

/// Says what an import of this bundle would remove or leave out
///
/// Stored credentials, counted per kind, as accounts, proxies and so on that lose at least one:
/// a password, a cookie, a key or a sign-in the bundle brings no value for. A bundle exported
/// without credentials removes all of them. `hotfolders_left_out` names the hot folders an import
/// skips, because an earlier one of the bundle watches the same folder in another spelling.
/// Nothing is changed, no value is decrypted, and no passphrase is asked for.
#[utoipa::path(
    post,
    path = "/api/v1/settings/import/preview",
    tag = "system",
    request_body = PreviewSettingsImportRequest,
    responses((status = 200, body = SettingsImportPreviewResponse), (status = 400, body = crate::error::ErrorBody))
)]
pub async fn preview_settings_import(
    State(state): State<AppState>,
    Json(mut request): Json<PreviewSettingsImportRequest>,
) -> Result<Json<SettingsImportPreviewResponse>, ApiError> {
    validate_header(&request.bundle)?;
    validate_references(&request.bundle)?;
    Ok(Json(SettingsImportPreviewResponse {
        credentials_removed: removed_credentials(&state, &request.bundle).await?,
        hotfolders_left_out: leave_out_repeated_hotfolders(&mut request.bundle).await?,
    }))
}

/// Whether the place `id` names has a stored value and the bundle brings none for it.
fn loses<Id: PartialEq>(stored: bool, id: &Id, brought: &[(Id, bool)]) -> bool {
    stored
        && !brought
            .iter()
            .any(|(other, has_value)| other == id && *has_value)
}

/// Counts the stored credentials that are gone once `bundle` is imported.
pub(super) async fn removed_credentials(
    state: &AppState,
    bundle: &SettingsBundle,
) -> Result<RemovedCredentials, ApiError> {
    let database = &state.database;
    let mut removed = RemovedCredentials::default();

    let secrets = brought(&bundle.accounts, |value| (value.id, &value.secret_slot));
    let cookies = brought(&bundle.accounts, |value| (value.id, &value.cookies_slot));
    for account in database.list_accounts().await? {
        let named = bundle
            .accounts
            .iter()
            .any(|value| value.id == account.id && value.provider == account.provider);
        let signed_in = !named
            && database.auth_flow(account.id).await?.is_some_and(|flow| {
                flow.refresh_ref.is_some() || flow.access_ref.is_some() || flow.key_ref.is_some()
            });
        if signed_in
            || loses(account.has_secret, &account.id, &secrets)
            || loses(account.has_cookies, &account.id, &cookies)
        {
            removed.accounts += 1;
        }
    }

    let secrets = brought(&bundle.proxy_profiles, |value| {
        (value.id, &value.secret_slot)
    });
    for profile in database.list_proxy_profiles().await? {
        if loses(profile.secret_ref.is_some(), &profile.id, &secrets) {
            removed.proxy_profiles += 1;
        }
    }

    let passwords = brought(&bundle.usenet_servers, |value| {
        (value.id, &value.password_slot)
    });
    for server in database.list_usenet_servers().await? {
        let stored = database
            .usenet_connection_config(server.id)
            .await?
            .is_some_and(|config| config.password_ref.is_some());
        if loses(stored, &server.id, &passwords) {
            removed.usenet_servers += 1;
        }
    }

    let secrets = brought(&bundle.auth_profiles, |value| {
        (value.id, &value.secret_slot)
    });
    let certificates = brought(&bundle.auth_profiles, |value| {
        (value.id, &value.certificate_slot)
    });
    for profile in database.list_auth_profiles().await? {
        if loses(profile.secret_ref.is_some(), &profile.id, &secrets)
            || loses(
                profile.certificate_ref.is_some(),
                &profile.id,
                &certificates,
            )
        {
            removed.auth_profiles += 1;
        }
    }

    let keys = brought(&bundle.indexers, |value| (value.id, &value.secret_slot));
    for indexer in database.list_indexers().await? {
        if loses(indexer.secret_ref.is_some(), &indexer.id, &keys) {
            removed.indexers += 1;
        }
    }

    let keys = brought(&bundle.subscriptions, |value| {
        (value.id, &value.secret_slot)
    });
    for subscription in database.list_subscriptions().await? {
        if loses(subscription.secret_ref.is_some(), &subscription.id, &keys) {
            removed.subscriptions += 1;
        }
    }
    Ok(removed)
}

/// Every row of the bundle with whether it brings a value for one of its credentials.
fn brought<Row, Id>(
    rows: &[Row],
    place: impl Fn(&Row) -> (Id, &Option<String>),
) -> Vec<(Id, bool)> {
    rows.iter()
        .map(|row| {
            let (id, slot) = place(row);
            (id, slot.is_some())
        })
        .collect()
}
