//! The LinkGrabber packages: the list, editing one or many, their order and the order of the
//! mixed list, regrouping, removal and enqueueing.

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
};
use rd_api_core::extract::{Json, Path};
use rd_api_core::list_bounds::{total_header, validate_bulk};
use rd_core::{CollectorPackage, CollectorPackageId};
use rd_db::{CollectorPackageChange, StoreErrorKind};

use super::message;
use crate::{
    ApiError, AppState,
    dto::{
        CollectorPackageBulkRequest, CollectorPackageEnqueueRequest,
        CollectorPackageReorderRequest, CollectorPackageUpdateRequest, GrabberEntryReorderRequest,
        MessageResponse, PageQuery,
    },
};

/// Every LinkGrabber package in its list order; `limit`/`offset` cut a page out (API-15).
#[utoipa::path(get, path = "/api/v1/collector/packages", tag = "collector", params(PageQuery), responses((status = 200, body = [rd_core::CollectorPackage], headers(("x-total-count" = u64, description = "How many rows the whole list holds; sent only when `limit` or `offset` asked for a page"))), (status = 400)))]
pub async fn list_collector_packages(
    State(state): State<AppState>,
    rd_api_core::list_bounds::Page(page): rd_api_core::list_bounds::Page,
) -> Result<(HeaderMap, Json<Vec<CollectorPackage>>), ApiError> {
    let Some(window) = page.window()? else {
        return Ok((
            HeaderMap::new(),
            Json(state.database.list_collector_packages().await?),
        ));
    };
    let (offset, limit) = window.rows();
    let (packages, total) = state
        .database
        .collector_packages_page(offset, limit)
        .await?;
    Ok((total_header(Some(window), total), Json(packages)))
}

#[utoipa::path(patch, path = "/api/v1/collector/packages/{id}", tag = "collector", params(("id" = rd_core::CollectorPackageId, Path)), request_body = CollectorPackageUpdateRequest, responses((status = 200, body = rd_core::CollectorPackage), (status = 404)))]
pub async fn update_collector_package(
    State(state): State<AppState>,
    Path(id): Path<CollectorPackageId>,
    Json(request): Json<CollectorPackageUpdateRequest>,
) -> Result<Json<CollectorPackage>, ApiError> {
    let change = package_change(
        &state,
        request.name,
        request.category_id,
        request.clear_category,
        request.priority,
        request.password,
        request.clear_password,
        crate::postprocess_handlers::postprocess_change(
            request.postprocess_level,
            request.clear_postprocess_level,
            request.script,
            request.clear_script,
        )?,
    )
    .await?;
    state
        .database
        .update_collector_packages(vec![id], change)
        .await?
        .pop()
        .map(Json)
        .ok_or_else(crate::error_codes::package_not_found)
}

#[utoipa::path(post, path = "/api/v1/collector/packages/bulk", tag = "collector", request_body = CollectorPackageBulkRequest, responses((status = 200, body = [rd_core::CollectorPackage])))]
pub async fn bulk_update_collector_packages(
    State(state): State<AppState>,
    Json(request): Json<CollectorPackageBulkRequest>,
) -> Result<Json<Vec<CollectorPackage>>, ApiError> {
    validate_bulk(request.ids.len())?;
    let change = package_change(
        &state,
        None,
        request.category_id,
        request.clear_category,
        request.priority,
        None,
        false,
        crate::postprocess_handlers::postprocess_change(
            request.postprocess_level,
            request.clear_postprocess_level,
            request.script,
            request.clear_script,
        )?,
    )
    .await?;
    Ok(Json(
        state
            .database
            .update_collector_packages(request.ids, change)
            .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/collector/packages/reorder", tag = "collector", request_body = CollectorPackageReorderRequest, responses((status = 200, body = MessageResponse)))]
pub async fn reorder_collector_packages(
    State(state): State<AppState>,
    Json(request): Json<CollectorPackageReorderRequest>,
) -> Result<Json<MessageResponse>, ApiError> {
    crate::error_codes::validate_reorder_size(request.ids.len())?;
    state
        .database
        .reorder_collector_packages(request.ids)
        .await?;
    Ok(message("collector.order_saved", "Order saved"))
}

/// The manual order of the LinkGrabber list, both kinds in one sequence.
///
/// `POST /api/v1/collector/packages/reorder` can only number the collector packages, so an NZB
/// import sat wherever its creation time put it and could not be dragged at all. This endpoint
/// takes the mixed list and writes one sequence over both tables in a single transaction.
///
/// The body is a *slice* of that order: the entries that moved, and the `after` entry they were
/// dropped behind. Everything else keeps its relative order, so a drag costs the same two entries
/// whether the row sits at the top of the list or three thousand rows down. That is why the
/// ordinary bulk bound fits: it limits how many rows one gesture may move, not how deep into the
/// list the gesture reached. An earlier version had no anchor, so the list could only describe a
/// prefix and a move below entry 500 was refused for its depth alone.
#[utoipa::path(post, path = "/api/v1/collector/entries/reorder", tag = "collector", request_body = GrabberEntryReorderRequest, responses((status = 200, body = MessageResponse), (status = 400), (status = 404), (status = 409)))]
pub async fn reorder_grabber_entries(
    State(state): State<AppState>,
    Json(request): Json<GrabberEntryReorderRequest>,
) -> Result<Json<MessageResponse>, ApiError> {
    crate::error_codes::validate_reorder_size(request.entries.len())?;
    // The anchor is spliced *behind*, so it cannot also be one of the entries being moved: it
    // leaves the sequence together with them, and nothing is left to splice behind. The store
    // sees only an anchor it cannot find at that point; here both halves of the request are
    // still visible, so this is the one place the mistake can be named for what it is.
    if let Some(after) = request.after
        && request.entries.contains(&after)
    {
        return Err(ApiError::bad_request(
            "collector.entry_anchor_listed",
            "The anchor entry cannot be one of the entries being moved",
        ));
    }
    state
        .database
        .reorder_grabber_entries(request.entries, request.after)
        .await
        .map_err(|error| {
            crate::error_codes::store_error(
                error,
                "collector.entry_not_found",
                "LinkGrabber entry not found",
                rd_db::StoreErrorKind::Duplicate,
                "collector.entry_duplicate",
                "LinkGrabber entry listed more than once",
            )
        })?;
    Ok(message("collector.order_saved", "Order saved"))
}

#[utoipa::path(post, path = "/api/v1/collector/packages/regroup", tag = "collector", responses((status = 200, body = MessageResponse)))]
pub async fn regroup_collector_packages(
    State(state): State<AppState>,
) -> Result<Json<MessageResponse>, ApiError> {
    let batches: Vec<_> = state
        .database
        .list_collector_packages()
        .await?
        .into_iter()
        .map(|package| package.batch_id)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    state.database.regroup_collector_batches(batches).await?;
    Ok(message(
        "collector.packages_regrouped",
        "Packages regrouped",
    ))
}

#[utoipa::path(delete, path = "/api/v1/collector/packages/{id}", tag = "collector", params(("id" = rd_core::CollectorPackageId, Path)), responses((status = 200, body = MessageResponse), (status = 404), (status = 409)))]
pub async fn delete_collector_package(
    State(state): State<AppState>,
    Path(id): Path<CollectorPackageId>,
) -> Result<Json<MessageResponse>, ApiError> {
    state
        .database
        .delete_collector_package(id)
        .await
        .map_err(|error| {
            crate::error_codes::store_error(
                error,
                "package.not_found",
                "Package not found",
                StoreErrorKind::Busy,
                "collector.package_busy",
                "Package is being checked or enqueued",
            )
        })?;
    crate::torrent_intake::prune_checked_torrents(&state).await;
    Ok(message(
        "collector.package_removed",
        "Package removed from the LinkGrabber",
    ))
}

#[utoipa::path(post, path = "/api/v1/collector/packages/{id}/enqueue", tag = "collector", params(("id" = rd_core::CollectorPackageId, Path)), responses((status = 201, body = rd_core::DownloadPackage), (status = 409)))]
pub async fn enqueue_collector_package(
    State(state): State<AppState>,
    Path(id): Path<CollectorPackageId>,
) -> Result<(StatusCode, Json<rd_core::DownloadPackage>), ApiError> {
    let outcome = crate::collector_enqueue::enqueue_package(&state, id, false, None).await?;
    Ok((StatusCode::CREATED, Json(outcome.package)))
}

#[utoipa::path(post, path = "/api/v1/collector/packages/enqueue", tag = "collector", request_body = CollectorPackageEnqueueRequest, responses((status = 201, body = crate::dto::CollectorEnqueueBatchResponse)))]
pub async fn enqueue_collector_packages(
    State(state): State<AppState>,
    Json(request): Json<CollectorPackageEnqueueRequest>,
) -> Result<(StatusCode, Json<crate::dto::CollectorEnqueueBatchResponse>), ApiError> {
    let outcome =
        enqueue_packages_inner(&state, request.ids, request.paused, request.candidate_ids).await?;
    Ok((
        StatusCode::CREATED,
        Json(crate::dto::CollectorEnqueueBatchResponse {
            first_error: outcome
                .failures
                .first()
                .map(|(_, error)| error.message().to_owned()),
            failed: u32::try_from(outcome.failures.len()).unwrap_or(u32::MAX),
            created: outcome.created,
            free_download_files: outcome.free_download_files,
        }),
    ))
}

/// What enqueueing several LinkGrabber packages came to, when at least one of them made it.
pub struct EnqueuedPackages {
    /// The download packages created, in the order their LinkGrabber packages were named.
    pub created: Vec<rd_core::DownloadPackage>,
    /// Files enqueued without a provider account (a free or direct download attempt).
    pub free_download_files: u32,
    /// Each package that could not be enqueued, with the error that says why.
    pub failures: Vec<(CollectorPackageId, ApiError)>,
}

/// Enqueues the packages one by one: `POST /api/v1/collector/packages/enqueue` and the
/// `enqueue_collector` tool, so both count, report and fail alike (RD-1560-15).
///
/// A partial failure is part of the answer; when nothing was enqueued, the first package's error
/// is the answer, with its own code -- the tool used to replace it with a generic one.
pub async fn enqueue_packages_inner(
    state: &AppState,
    ids: Vec<CollectorPackageId>,
    paused: bool,
    only: Option<Vec<rd_core::CandidateId>>,
) -> Result<EnqueuedPackages, ApiError> {
    validate_bulk(ids.len())?;
    let mut outcome = EnqueuedPackages {
        created: Vec::with_capacity(ids.len()),
        free_download_files: 0,
        failures: Vec::new(),
    };
    for id in ids {
        match crate::collector_enqueue::enqueue_package(state, id, paused, only.clone()).await {
            Ok(enqueued) => {
                outcome.created.push(enqueued.package);
                outcome.free_download_files += enqueued.free_download_files;
            }
            Err(error) => {
                tracing::warn!(package_id = %id, message = error.message(), "enqueue failed");
                outcome.failures.push((id, error));
            }
        }
    }
    if outcome.created.is_empty() && !outcome.failures.is_empty() {
        return Err(outcome.failures.swap_remove(0).1);
    }
    Ok(outcome)
}

#[expect(clippy::too_many_arguments)]
async fn package_change(
    state: &AppState,
    name: Option<String>,
    category_id: Option<rd_core::CategoryId>,
    clear_category: bool,
    priority: Option<rd_core::DownloadPriority>,
    password: Option<String>,
    clear_password: bool,
    postprocess: crate::postprocess_handlers::PostprocessChange,
) -> Result<CollectorPackageChange, ApiError> {
    // The checks a package is created with, too (RD-1560-09).
    let name = name
        .as_deref()
        .map(rd_api_core::input_checks::package_name)
        .transpose()?;
    if let Some(id) = category_id
        && !state
            .database
            .list_categories()
            .await?
            .iter()
            .any(|category| category.id == id)
    {
        return Err(ApiError::bad_request(
            "category.not_found",
            "Category not found",
        ));
    }
    let category = if clear_category {
        Some(None)
    } else {
        category_id.map(Some)
    };
    let password = match (password, clear_password) {
        (_, true) => Some(None),
        (Some(value), false) => Some(Some(rd_api_core::input_checks::package_password(&value)?)),
        (None, false) => None,
    };
    if name.is_none()
        && category.is_none()
        && priority.is_none()
        && password.is_none()
        && postprocess.level.is_none()
        && postprocess.script.is_none()
    {
        return Err(ApiError::bad_request(
            "package.no_change",
            "No change specified",
        ));
    }
    Ok(CollectorPackageChange {
        name,
        category_id: category,
        priority,
        password,
        postprocess_level: postprocess.level,
        script: postprocess.script,
    })
}
