//! A category's default priority (RD-1590-04): what a new package of the category gets when it
//! brings no priority of its own. Its own route, like the download window, so the category
//! editor's save never touches it.

use rd_core::{CategoryId, DownloadPriority};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::*;

/// Sets or removes a category's default priority.
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(default, deny_unknown_fields)]
pub struct CategoryDefaultPriorityRequest {
    /// `low`, `normal` or `high`; `null` removes it, and the category's new packages stay at
    /// `normal`. A package that states a priority of its own keeps it.
    pub default_priority: Option<DownloadPriority>,
}

/// A category's default priority as stored.
#[derive(Debug, Serialize, ToSchema)]
pub struct CategoryDefaultPriorityResponse {
    /// The category.
    pub category_id: CategoryId,
    /// The default priority now stored; `null` for none.
    pub default_priority: Option<DownloadPriority>,
}

/// Set or remove a category's default priority.
///
/// A new package of the category that brings no priority of its own (`normal`) gets it; packages
/// already in the queue keep theirs. `null` removes it.
#[utoipa::path(
    put,
    path = "/api/v1/categories/{id}/default-priority",
    tag = "configuration",
    params(("id" = rd_core::CategoryId, Path, description = "The category")),
    request_body = CategoryDefaultPriorityRequest,
    responses(
        (status = 200, body = CategoryDefaultPriorityResponse),
        (status = 400, body = crate::error::ErrorBody),
        (status = 404, body = crate::error::ErrorBody)
    )
)]
pub async fn set_category_default_priority(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<CategoryId>,
    Json(request): Json<CategoryDefaultPriorityRequest>,
) -> Result<Json<CategoryDefaultPriorityResponse>, ApiError> {
    if !state
        .database
        .set_category_default_priority(id, request.default_priority)
        .await?
    {
        return Err(ApiError::not_found(
            "category.not_found",
            "Category not found",
        ));
    }
    Ok(Json(CategoryDefaultPriorityResponse {
        category_id: id,
        default_priority: request.default_priority,
    }))
}
