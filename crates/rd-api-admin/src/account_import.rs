//! Provider accounts taken over from another download manager's account file (RD-1590-01).
//!
//! Two steps, and nothing decrypted is kept between them (owner, 2026-12-15):
//!
//! 1. `POST /api/v1/accounts/import/preview` reads the uploaded file -- the encrypted account
//!    file, or a backup ZIP holding it -- and answers every account in it with its provider,
//!    its user and what the import can do with it. Never a password, a key or a cookie.
//! 2. `POST /api/v1/accounts/import` takes the same file again with the entries the person
//!    chose, and creates each through [`crate::config_handlers::create_account`]: the same
//!    checks, the password into `rd-secrets`, never into the database. An account of the same
//!    provider and user is not created twice. Each created account can be checked at once, as
//!    `POST /api/v1/accounts/{id}/test` does.
//!
//! The decrypted file lives in memory only, in buffers that are zeroed when dropped; the
//! password `create_account` takes is handed over as the `String` it asks for.
//!
//! MCP has the preview alone: the take-over runs in the interface only, so the file with the
//! passwords never passes through a model (owner, 2026-12-15).

use std::collections::BTreeSet;

use axum::extract::State;
use rd_api_core::container_upload::JsonOrMultipart;
use rd_api_core::extract::{Json, Path as AxumPath};

use crate::{ApiError, AppState, dto::CreateAccountRequest};

mod dto;
mod file;
mod mapping;
mod source;
#[cfg(test)]
mod tests;

pub use dto::{
    AccountImportEntry, AccountImportOutcome, AccountImportPreview, AccountImportPreviewRequest,
    AccountImportRequest, AccountImportResponse, AccountImportResult,
};
#[cfg(any(test, feature = "test-support"))]
pub use file::seal_account_file;
pub use file::{ACCOUNT_FILE_NAME, MAX_ACCOUNT_FILE_BYTES};
pub use mapping::AccountImportStatus;
pub use source::MAX_BACKUP_BYTES;

use file::SourceAccount;
use mapping::{KnownAccount, Verdict, classify};
use source::Uploaded;

/// The preview's body: an upload, or the JSON document.
pub type AccountImportPreviewBody = JsonOrMultipart<AccountImportPreviewRequest>;
/// The import's body: an upload, or the JSON document.
pub type AccountImportBody = JsonOrMultipart<AccountImportRequest>;

/// The longest label the accounts form takes.
const MAX_LABEL_CHARS: usize = 100;

/// Preview the accounts in another program's account file.
///
/// The upload is the account file, a backup of the program's folder, or the file picked from the
/// folder. The answer lists each account with its status and never a password; nothing is stored.
#[utoipa::path(
    post,
    path = "/api/v1/accounts/import/preview",
    tag = "configuration",
    request_body(content((Vec<u8> = "multipart/form-data"), (AccountImportPreviewRequest = "application/json"))),
    responses(
        (status = 200, body = AccountImportPreview),
        (status = 400, description = "The file is cut off, cannot be decrypted, is not JSON or not a list of accounts (`account_import.*`), or a backup without a readable account file (`import.*`)", body = crate::error::ErrorBody),
        (status = 413, description = "The account file exceeds 4 MiB or the backup 64 MiB (48 MiB as base64 JSON)", body = crate::error::ErrorBody)
    )
)]
pub async fn preview_account_import(
    State(state): State<AppState>,
    body: AccountImportPreviewBody,
) -> Result<Json<AccountImportPreview>, ApiError> {
    let uploaded = match body {
        JsonOrMultipart::Multipart(multipart) => Uploaded::from_multipart(multipart).await?,
        JsonOrMultipart::Json(request) => {
            Uploaded::from_json(&request.content, request.file_name, None, false)?
        }
    };
    let accounts = uploaded.accounts()?;
    let mut known = known_accounts(&state).await?;
    let providers = rd_provider_registry::all();
    let entries = accounts
        .iter()
        .zip(0_u32..)
        .map(|(account, entry)| {
            let verdict = classify(account, &providers, &known);
            // A second account of the same provider and user further down the file is the
            // duplicate of the first.
            if let (AccountImportStatus::Importable, Some(provider)) =
                (verdict.status, verdict.provider.as_deref())
            {
                known.push(KnownAccount::new(provider, Some(&account.user)));
            }
            entry_of(entry, account, verdict)
        })
        .collect();
    Ok(Json(AccountImportPreview { entries }))
}

fn entry_of(entry: u32, account: &SourceAccount, verdict: Verdict) -> AccountImportEntry {
    AccountImportEntry {
        entry,
        host: account.host.clone(),
        provider: verdict.provider,
        provider_name: verdict.provider_name,
        username: account.user.clone(),
        enabled: account.enabled,
        status: verdict.status,
        selected: verdict.status == AccountImportStatus::Importable && account.enabled,
    }
}

/// Take over the chosen accounts from another program's account file.
///
/// The same file as for the preview, with the entries to create. Each account is created as from
/// the accounts form and, if asked, checked; the answer names each entry's outcome.
#[utoipa::path(
    post,
    path = "/api/v1/accounts/import",
    tag = "configuration",
    request_body(content((Vec<u8> = "multipart/form-data"), (AccountImportRequest = "application/json"))),
    responses(
        (status = 200, body = AccountImportResponse),
        (status = 400, description = "The file is refused as in the preview, or the selection names an entry the file does not hold (`account_import.entry_unknown`); nothing was created", body = crate::error::ErrorBody),
        (status = 413, description = "As in the preview", body = crate::error::ErrorBody)
    )
)]
pub async fn import_accounts(
    State(state): State<AppState>,
    body: AccountImportBody,
) -> Result<Json<AccountImportResponse>, ApiError> {
    let uploaded = match body {
        JsonOrMultipart::Multipart(multipart) => Uploaded::from_multipart(multipart).await?,
        JsonOrMultipart::Json(request) => Uploaded::from_json(
            &request.content,
            request.file_name,
            Some(request.entries),
            request.check,
        )?,
    };
    let accounts = uploaded.accounts()?;
    let selection = selection(
        uploaded.entries.as_deref().unwrap_or_default(),
        accounts.len(),
    )?;
    let mut known = known_accounts(&state).await?;
    let providers = rd_provider_registry::all();
    let mut results = Vec::with_capacity(selection.len());
    for entry in selection {
        let Some(account) = usize::try_from(entry)
            .ok()
            .and_then(|index| accounts.get(index))
        else {
            continue;
        };
        let verdict = classify(account, &providers, &known);
        let mut result = AccountImportResult {
            entry,
            outcome: AccountImportOutcome::Skipped,
            status: verdict.status,
            account_id: None,
            code: None,
            check: None,
            check_code: None,
        };
        if verdict.status == AccountImportStatus::Importable
            && let Some(provider) = verdict.provider.clone()
        {
            match create(&state, account, &provider, &verdict).await {
                Ok(created) => {
                    known.push(KnownAccount::new(&provider, Some(&account.user)));
                    result.outcome = AccountImportOutcome::Created;
                    result.account_id = Some(created.id);
                    if uploaded.check && created.enabled {
                        match crate::config_handlers::test_account(
                            State(state.clone()),
                            AxumPath(created.id),
                        )
                        .await
                        {
                            Ok(Json(answer)) => result.check = Some(answer),
                            Err(error) => result.check_code = Some(error.code().to_owned()),
                        }
                    }
                }
                Err(error) => {
                    result.outcome = AccountImportOutcome::Failed;
                    result.code = Some(error.code().to_owned());
                }
            }
        }
        results.push(result);
    }
    Ok(Json(AccountImportResponse { results }))
}

/// The selection in its order, each entry once; an entry the file does not hold refuses the
/// whole request before anything is created.
fn selection(entries: &[u32], available: usize) -> Result<Vec<u32>, ApiError> {
    if let Some(unknown) = entries.iter().find(|entry| {
        usize::try_from(**entry)
            .ok()
            .is_none_or(|index| index >= available)
    }) {
        return Err(ApiError::bad_request(
            "account_import.entry_unknown",
            "The selection names an account the file does not hold",
        )
        .with_param("entry", unknown));
    }
    let mut seen = BTreeSet::new();
    Ok(entries
        .iter()
        .copied()
        .filter(|entry| seen.insert(*entry))
        .collect())
}

async fn known_accounts(state: &AppState) -> Result<Vec<KnownAccount>, ApiError> {
    Ok(state
        .database
        .list_accounts()
        .await?
        .iter()
        .map(|account| KnownAccount::new(&account.provider, account.username.as_deref()))
        .collect())
}

/// Creates one account through the accounts route's own handler.
async fn create(
    state: &AppState,
    account: &SourceAccount,
    provider: &str,
    verdict: &Verdict,
) -> Result<rd_core::Account, ApiError> {
    let name = verdict.provider_name.as_deref().unwrap_or(provider);
    let label = if account.user.is_empty() {
        name.to_owned()
    } else {
        format!("{name} ({})", account.user)
    };
    let request = CreateAccountRequest {
        provider: provider.to_owned(),
        label: label.chars().take(MAX_LABEL_CHARS).collect(),
        username: (!account.user.is_empty()).then(|| account.user.clone()),
        credential_mode: verdict.credential_mode,
        secret: Some(account.password.as_str().to_owned()),
        cookies: None,
        proxy_profile_id: None,
        enabled: account.enabled,
    };
    let (_, Json(created)) =
        crate::config_handlers::create_account(State(state.clone()), Json(request)).await?;
    Ok(created)
}
