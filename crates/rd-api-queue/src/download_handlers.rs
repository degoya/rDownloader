use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
};
use rd_api_core::extract::{Json, Path};
use rd_core::DownloadId;
use rd_db::StoreErrorKind;
use url::Url;

use crate::{
    ApiError, AppState,
    dto::{
        CreateDownloadRequest, DownloadAccountWait, DownloadBulkAction, DownloadBulkRequest,
        DownloadBulkResponse, DownloadExtractRequest, DownloadHostWait, DownloadProgressEntry,
        DownloadRateEntry, DownloadRatesResponse, DownloadRenameRequest, DownloadSummaryResponse,
        MessageResponse, PageQuery, StorageSpace, UsenetServerConnections,
    },
    error_codes::parse_id,
};
use rd_api_core::list_bounds::{total_header, validate_bulk};

mod bulk_filter;
mod bulk_removal;
mod create;
mod overview;
mod removal;
mod reresolve;
mod summary;

pub use bulk_filter::apply_download_action_to;
pub(crate) use bulk_removal::remove_files;
pub use create::*;
pub(crate) use removal::*;
pub use reresolve::*;
pub use summary::*;

/// Every download in queue order; `limit`/`offset` cut a page out of that order (API-15), and
/// the database cuts it: only the page is read, not the table (RD-1120-17).
///
/// `source` is the whole address for a session and a token with `api:queue`; every other token
/// reads scheme, host and file name, here and wherever else an answer names an address.
#[utoipa::path(get, path = "/api/v1/downloads", tag = "downloads", params(PageQuery), responses((status = 200, body = [rd_core::DownloadFile], headers(("x-total-count" = u64, description = "How many rows the whole list holds; sent only when `limit` or `offset` asked for a page"))), (status = 400)))]
pub async fn list_downloads(
    State(state): State<AppState>,
    rd_api_core::list_bounds::Page(page): rd_api_core::list_bounds::Page,
) -> Result<(HeaderMap, Json<Vec<rd_core::DownloadFile>>), ApiError> {
    let Some(window) = page.window()? else {
        return Ok((
            HeaderMap::new(),
            Json(state.database.list_downloads().await?),
        ));
    };
    let (offset, limit) = window.rows();
    let (downloads, total) = state.database.downloads_page(offset, limit).await?;
    Ok((total_header(Some(window), total), Json(downloads)))
}

#[utoipa::path(patch, path = "/api/v1/downloads/{id}", tag = "downloads", params(("id" = String, Path)), request_body = DownloadRenameRequest, responses((status = 200, body = rd_core::DownloadFile), (status = 404), (status = 409)))]
pub async fn rename_download(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<DownloadRenameRequest>,
) -> Result<Json<rd_core::DownloadFile>, ApiError> {
    let file_name = rd_files::sanitize_file_name(request.file_name.trim());
    if file_name.is_empty() || file_name.chars().count() > 255 {
        return Err(ApiError::bad_request(
            "download.file_name_length",
            "File name must be between 1 and 255 characters",
        )
        .with_param("max", 255));
    }
    state
        .database
        .rename_download(
            parse_id::<DownloadId>(&id)?,
            // As typed: the store takes a password marker off before it cleans the name.
            request.file_name.trim().to_owned(),
        )
        .await
        .map(Json)
        .map_err(|error| match rd_db::store_kind(&error) {
            Some(StoreErrorKind::WrongState) => ApiError::conflict(
                "download.rename_state",
                "Only queued, paused or failed downloads can be renamed",
            ),
            Some(StoreErrorKind::NotFound) => crate::error_codes::download_not_found(),
            _ => ApiError::from(error),
        })
}

/// Applies one action to many files, named by id or by a filter.
///
/// `remove` takes a finished file's unneeded mirrors off the list with it, as the removal of one
/// file does; `affected` counts only the files that were named.
#[utoipa::path(post, path = "/api/v1/downloads/bulk", tag = "downloads", request_body = DownloadBulkRequest, responses((status = 200, body = DownloadBulkResponse)))]
pub async fn bulk_downloads(
    State(state): State<AppState>,
    Json(request): Json<DownloadBulkRequest>,
) -> Result<Json<DownloadBulkResponse>, ApiError> {
    Ok(Json(
        bulk_filter::apply_download_action_to(&state, request.action, request.ids, request.filter)
            .await?,
    ))
}

pub async fn apply_download_action(
    state: &AppState,
    action: DownloadBulkAction,
    ids: Vec<DownloadId>,
) -> Result<DownloadBulkResponse, ApiError> {
    validate_bulk(ids.len())?;
    Ok(act_on_ids(state, action, ids).await)
}

/// The action on every id, each refusal reported in the answer rather than failing the batch.
async fn act_on_ids(
    state: &AppState,
    action: DownloadBulkAction,
    ids: Vec<DownloadId>,
) -> DownloadBulkResponse {
    let mut affected = 0_u32;
    let mut errors = Vec::new();
    let mut refusals = Vec::new();
    // The removal (RD-1120-17), the pause and the resume (RD-1250-08) go through the writer
    // once for the whole batch; every other action is still one call per id.
    let results = match action {
        DownloadBulkAction::Remove => remove_keeping_data(state, &ids).await,
        DownloadBulkAction::Pause => state.scheduler.pause_many(&ids).await,
        DownloadBulkAction::Resume => state.scheduler.resume_many(&ids).await,
        _ => {
            let mut results = Vec::with_capacity(ids.len());
            for &id in &ids {
                results.push(apply_to_one(state, action, id).await);
            }
            results
        }
    };
    for (id, result) in ids.into_iter().zip(results) {
        match result {
            Ok(()) => affected += 1,
            Err(error) => {
                errors.push(format!("{id}: {error}"));
                refusals.push(bulk_refusal(action, error).into_message());
            }
        }
    }
    DownloadBulkResponse {
        affected,
        errors,
        refusals,
    }
}

/// The bulk action's removal: the partial data stays, as it always has there.
async fn remove_keeping_data(state: &AppState, ids: &[DownloadId]) -> Vec<anyhow::Result<()>> {
    let files: Vec<_> = ids.iter().map(|&id| (id, Discard::Nothing)).collect();
    remove_files(state, &files).await
}

/// One id of a batch, by the path its single endpoint takes.
async fn apply_to_one(
    state: &AppState,
    action: DownloadBulkAction,
    id: DownloadId,
) -> anyhow::Result<()> {
    match action {
        DownloadBulkAction::Pause => state.scheduler.pause(id).await,
        DownloadBulkAction::Resume => state.scheduler.resume(id).await,
        DownloadBulkAction::Cancel => state.scheduler.cancel(id).await,
        DownloadBulkAction::Remove => remove_keeping_data(state, &[id])
            .await
            .into_iter()
            .collect(),
        DownloadBulkAction::Reset => reset_download_file(state, id, false).await,
        DownloadBulkAction::ResetDeleteFiles => reset_download_file(state, id, true).await,
    }
}

/// The coded refusal of one file in a batch, the same code its single endpoint answers with.
fn bulk_refusal(action: DownloadBulkAction, error: anyhow::Error) -> ApiError {
    if refused(&error, StoreErrorKind::NotFound) {
        return crate::error_codes::download_not_found();
    }
    if error
        .downcast_ref::<rd_scheduler::mirrors::MirrorTaken>()
        .is_some()
    {
        return ApiError::conflict(
            "download.mirror_active",
            "Another link to this file is already downloading",
        );
    }
    if error.downcast_ref::<rd_scheduler::NzbDropped>().is_some() {
        return nzb_dropped();
    }
    if !refused(&error, StoreErrorKind::WrongState) {
        return error.into();
    }
    match action {
        DownloadBulkAction::Cancel => ApiError::conflict(
            "download.cancel_state",
            "The download cannot be cancelled in its current state",
        ),
        DownloadBulkAction::Remove => ApiError::conflict(
            "download.active_must_pause",
            "Active downloads must be cancelled or paused before removal",
        ),
        DownloadBulkAction::Reset | DownloadBulkAction::ResetDeleteFiles => reset_failure(error),
        DownloadBulkAction::Pause => ApiError::conflict(
            "download.pause_state",
            "The download cannot be paused in its current state",
        ),
        DownloadBulkAction::Resume => ApiError::conflict(
            "download.resume_state",
            "The download cannot be resumed in its current state",
        ),
    }
}

#[utoipa::path(post, path = "/api/v1/downloads/extract", tag = "downloads", request_body = DownloadExtractRequest, responses((status = 202, body = MessageResponse), (status = 409)))]
pub async fn extract_downloads(
    State(state): State<AppState>,
    Json(request): Json<DownloadExtractRequest>,
) -> Result<(StatusCode, Json<MessageResponse>), ApiError> {
    validate_bulk(request.ids.len())?;
    // The named rows, not the table (RD-1560-22); an id nobody has is passed over, as before.
    let mut packages: Vec<rd_core::PackageId> = Vec::new();
    for &id in &request.ids {
        if let Some(file) = state.database.get_download(id).await?
            && file.state == rd_core::DownloadState::Completed
        {
            packages.push(file.package_id);
        }
    }
    packages.sort();
    packages.dedup();
    if packages.is_empty() {
        return Err(ApiError::conflict(
            "download.none_completed",
            "None of the selected files is completed",
        ));
    }
    let count = packages.len();
    for package_id in packages {
        state
            .queue
            .extraction
            .request(package_id, rd_extract::ExtractionTrigger::Manual)
            .await?;
    }
    Ok((
        StatusCode::ACCEPTED,
        Json(
            MessageResponse::new(
                "package.extract_queued",
                format!("Extraction queued for {count} package(s)"),
            )
            .with_count(count),
        ),
    ))
}

#[utoipa::path(post, path = "/api/v1/downloads/{id}/pause", tag = "downloads", params(("id" = String, Path)), responses((status = 200, body = MessageResponse), (status = 404), (status = 409)))]
pub async fn pause_download(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<MessageResponse>, ApiError> {
    state
        .scheduler
        .pause(parse_id::<DownloadId>(&id)?)
        .await
        .map_err(|error| bulk_refusal(DownloadBulkAction::Pause, error))?;
    Ok(message("download.paused", "Download paused"))
}

#[utoipa::path(post, path = "/api/v1/downloads/{id}/resume", tag = "downloads", params(("id" = String, Path)), responses((status = 200, body = MessageResponse), (status = 404), (status = 409)))]
pub async fn resume_download(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<MessageResponse>, ApiError> {
    state
        .scheduler
        .resume(parse_id::<DownloadId>(&id)?)
        .await
        .map_err(|error| bulk_refusal(DownloadBulkAction::Resume, error))?;
    Ok(message("download.resumed", "Download resumed"))
}

#[utoipa::path(post, path = "/api/v1/downloads/{id}/cancel", tag = "downloads", params(("id" = String, Path)), responses((status = 200, body = MessageResponse), (status = 404), (status = 409)))]
pub async fn cancel_download(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<MessageResponse>, ApiError> {
    state
        .scheduler
        .cancel(parse_id::<DownloadId>(&id)?)
        .await
        .map_err(|error| {
            if refused(&error, StoreErrorKind::WrongState) {
                ApiError::conflict(
                    "download.cancel_state",
                    "The download cannot be cancelled in its current state",
                )
            } else if refused(&error, StoreErrorKind::NotFound) {
                crate::error_codes::download_not_found()
            } else {
                error.into()
            }
        })?;
    Ok(message("download.cancelled", "Download cancelled"))
}

#[utoipa::path(post, path = "/api/v1/downloads/{id}/reset", tag = "downloads", params(("id" = String, Path)), request_body = crate::dto::DownloadResetRequest, responses((status = 200, body = MessageResponse), (status = 404), (status = 409)))]
pub async fn reset_download(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<crate::dto::DownloadResetRequest>,
) -> Result<Json<MessageResponse>, ApiError> {
    let id = parse_id::<DownloadId>(&id)?;
    reset_download_file(&state, id, request.delete_completed_files)
        .await
        .map_err(reset_failure)?;
    Ok(message(
        "download.reset",
        "Download reset and queued again from the start",
    ))
}

/// A reset of a Usenet file whose NZB its package dropped: nothing left to fetch it from.
fn nzb_dropped() -> ApiError {
    ApiError::conflict(
        "download.nzb_dropped",
        "The NZB of this Usenet download was dropped, so it cannot be fetched again",
    )
}

/// Recognises a refusal from either layer of the reset and remove paths.
///
/// `rd-scheduler` checks the same two conditions before the store is ever reached, so it tags
/// its own refusals with the same reason `rd-db` uses. Neither layer's wording is read here,
/// which is the whole point: a reworded bail in either crate used to turn these documented
/// `409`s into `500`s with nothing to catch it.
fn refused(error: &anyhow::Error, kind: StoreErrorKind) -> bool {
    rd_db::store_kind(error) == Some(kind)
}

/// Maps the refusals of the reset path onto the codes the UI translates.
fn reset_failure(error: anyhow::Error) -> ApiError {
    if error.downcast_ref::<rd_scheduler::NzbDropped>().is_some() {
        return nzb_dropped();
    }
    if refused(&error, StoreErrorKind::WrongState) {
        ApiError::conflict(
            "download.active_must_pause",
            "Active downloads must be cancelled or paused before they can be reset",
        )
    } else if refused(&error, StoreErrorKind::NotFound) {
        crate::error_codes::download_not_found()
    } else {
        error.into()
    }
}

/// Removes one file from the download list.
///
/// A finished file stays on disk. The mirrors that waited beside it are of no use any more and
/// leave the list in the same step: those that wait, failed, were cancelled or were given up. One
/// that runs, is queued or was paused stays.
#[utoipa::path(delete, path = "/api/v1/downloads/{id}", tag = "downloads", params(("id" = String, Path)), responses((status = 200, body = MessageResponse), (status = 409)))]
pub async fn delete_download(
    State(state): State<AppState>,
    audit: crate::audit::AuditContext,
    Path(id): Path<String>,
) -> Result<Json<MessageResponse>, ApiError> {
    let id = parse_id::<DownloadId>(&id)?;
    remove_download(&state, id).await.map_err(|error| {
        if refused(&error, StoreErrorKind::WrongState) {
            ApiError::conflict(
                "download.active_must_pause",
                "Active downloads must be cancelled or paused before removal",
            )
        } else if refused(&error, StoreErrorKind::NotFound) {
            crate::error_codes::download_not_found()
        } else {
            error.into()
        }
    })?;
    crate::audit::record(
        &state,
        crate::audit::AuditEvent::success(rd_core::AuditAction::DownloadDeleted)
            .by(&audit)
            .target("download", id),
    )
    .await;
    Ok(message(
        "download.removed",
        "Download removed from the download list",
    ))
}

fn message(code: &str, value: &str) -> Json<MessageResponse> {
    Json(MessageResponse::new(code, value))
}

#[utoipa::path(put, path = "/api/v1/downloads/{id}/auth-profile", tag = "downloads", params(("id" = rd_core::DownloadId, Path)), request_body = crate::dto::SetDownloadAuthProfileRequest, responses((status = 200, body = rd_core::DownloadFile), (status = 404)))]
pub async fn set_download_auth_profile(
    State(state): State<AppState>,
    Path(id): Path<rd_core::DownloadId>,
    Json(request): Json<crate::dto::SetDownloadAuthProfileRequest>,
) -> Result<Json<rd_core::DownloadFile>, ApiError> {
    // A pinned profile must exist; silently storing a dangling id would only surface as a
    // failure at the next download attempt.
    if let rd_core::AuthProfileSelection::Pinned(profile_id) = request.auth_profile
        && state.database.auth_profile(profile_id).await?.is_none()
    {
        return Err(ApiError::not_found(
            "authprofile.not_found",
            "Auth profile not found",
        ));
    }
    state
        .database
        .set_download_auth_profile(id, request.auth_profile)
        .await
        .map_err(|_| crate::error_codes::download_not_found())?;
    state
        .database
        .get_download(id)
        .await?
        .map(Json)
        .ok_or_else(crate::error_codes::download_not_found)
}

#[cfg(test)]
#[path = "download_handlers_tests.rs"]
pub(crate) mod tests;
