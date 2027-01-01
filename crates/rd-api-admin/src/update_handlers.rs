//! The application update check over REST (RD-180-01), and the self-update it offers
//! (RD-180-02).
//!
//! Reading the status is `Read`, like the About page it sits beside: which version runs is no
//! secret from a status page. Checking is `Admin`: it makes the service reach out to GitHub on
//! the caller's word, and the channel it reads is the administrator's decision. Not audited,
//! like refreshing the tool manifest or a plugin repository: a check changes nothing but what
//! the status shows, and the channel it reads is a settings change, audited as one. Downloading
//! the offered update ahead of its install is `Admin` and not audited for the same reason: it
//! only puts the verified file where the install, which is audited, takes it from.

use axum::{extract::State, http::StatusCode};
use rd_api_core::extract::Json;

use crate::audit::AuditContext;
use crate::dto::{
    UpdateDownloadStatus, UpdateHelperRequest, UpdateInstallRequest, UpdateInstallStatus,
    UpdateStatusResponse,
};
use crate::{AppState, error::ApiError};

#[utoipa::path(get, path = "/api/v1/system/update", tag = "system", responses((status = 200, body = UpdateStatusResponse)))]
pub async fn get_update_status(State(state): State<AppState>) -> Json<UpdateStatusResponse> {
    Json(crate::update_request_service::status(&state).await)
}

/// Checks now and answers with the status. A manifest that was refused or could not be reached
/// is the status's `error_code`, not an error of this call: the check ran, and that is its
/// result. A build without the update signing key answers `409 update.not_configured`.
#[utoipa::path(
    post,
    path = "/api/v1/system/update/check",
    tag = "system",
    responses(
        (status = 200, body = UpdateStatusResponse),
        (status = 409, description = "This build carries no update signing key")
    )
)]
pub async fn check_for_updates(
    State(state): State<AppState>,
) -> Result<Json<UpdateStatusResponse>, ApiError> {
    match state.admin.updates.check().await {
        Ok(_) => Ok(Json(crate::update_request_service::status(&state).await)),
        Err(rd_update::UpdateError::NotConfigured) => Err(ApiError::conflict(
            "update.not_configured",
            "This build carries no update signing key; the update check is not configured",
        )),
        Err(error) => Err(anyhow::Error::new(error).into()),
    }
}

/// Installs the offered update and restarts (RD-180-02): answers at once with the step it begins
/// in, and `GET /api/v1/system/update` follows it through the restart. `Admin` and audited, like
/// stopping the service, which it does; no MCP tool, since it ends the session that would ask.
#[utoipa::path(
    post,
    path = "/api/v1/system/update/install",
    tag = "system",
    request_body = UpdateInstallRequest,
    responses(
        (status = 202, body = UpdateInstallStatus),
        (status = 409, body = crate::error::ErrorBody, description = "Nothing to install, not an installation that installs itself, downloads running, the program folder is not writable, or a disk has not enough free space for the new version, the copies of the database and the way back (update.not_enough_space, with folder, needed and available in bytes)")
    )
)]
pub async fn install_update(
    State(state): State<AppState>,
    audit: AuditContext,
    Json(request): Json<UpdateInstallRequest>,
) -> Result<(StatusCode, Json<UpdateInstallStatus>), ApiError> {
    let status = crate::update_install_service::start(&state, request, &audit).await?;
    Ok((StatusCode::ACCEPTED, Json(status)))
}

/// Asks the machine that runs this container for the offered update (RD-1760-04): writes the
/// backup before it, then a note for the update helper set up there, which holds the steps.
/// `GET /api/v1/system/update` follows it through the restart. Only a signed-in session, with the
/// password typed again or a sign-in without one a moment ago; a token never, and nobody while the
/// sign-in is switched off. Audited, refusals included.
#[utoipa::path(
    post,
    path = "/api/v1/system/update/request",
    tag = "system",
    request_body = UpdateHelperRequest,
    responses(
        (status = 202, body = UpdateInstallStatus),
        (status = 401, body = crate::error::ErrorBody, description = "The password did not match"),
        (status = 403, body = crate::error::ErrorBody, description = "Not a signed-in session, or the password is missing"),
        (status = 409, body = crate::error::ErrorBody, description = "No update helper that would run it now, nothing to install, downloads running, or the sign-in is switched off")
    )
)]
pub async fn request_update(
    State(state): State<AppState>,
    audit: AuditContext,
    client: crate::client::ClientAddress,
    Json(request): Json<UpdateHelperRequest>,
) -> Result<(StatusCode, Json<UpdateInstallStatus>), ApiError> {
    let status = crate::update_request_service::start(&state, request, &audit, client.0).await?;
    Ok((StatusCode::ACCEPTED, Json(status)))
}

/// Downloads the offered update in the background (RD-180-02, owner 2026-10-01): into the data
/// folder, held to the signed manifest's size and SHA-256, followed through `download` in
/// `GET /api/v1/system/update`. "Install and restart" then installs that file without fetching
/// it again. Only for an installation that installs itself; every other kind keeps its command
/// or the browser's download.
#[utoipa::path(
    post,
    path = "/api/v1/system/update/download",
    tag = "system",
    responses(
        (status = 202, body = UpdateDownloadStatus),
        (status = 409, body = crate::error::ErrorBody, description = "Nothing to download, or not an installation that installs itself")
    )
)]
pub async fn download_update(
    State(state): State<AppState>,
) -> Result<(StatusCode, Json<UpdateDownloadStatus>), ApiError> {
    let status = crate::update_install_service::start_download(&state).await?;
    Ok((StatusCode::ACCEPTED, Json(status)))
}
