//! REST surface for subscriptions (RD-080-07).
//!
//! Validation happens here rather than in the store, following the `stream_handlers`
//! precedent: the database is handed an already-clean `NewSubscription`, and every refusal
//! carries a stable code the UI translates.

use axum::{Extension, extract::State, http::StatusCode};
use rd_api_core::auth::{Granted, caller_reads_archive_passwords};
use rd_api_core::credential_address::{CredentialAddress, EditedCredential, require_credentials};
use rd_api_core::extract::{Json, Path, Query};
use rd_api_core::input_checks::{TextLimit, required_text};
use rd_core::{
    BacklogPolicy, DownloadPriority, MAX_FILTER_PATTERNS, MAX_POLL_INTERVAL_SECONDS, Subscription,
    SubscriptionBulkStateResponse, SubscriptionFilters, SubscriptionHistoryClearResponse,
    SubscriptionId, SubscriptionItemId, SubscriptionItemPage, SubscriptionItemState,
    SubscriptionKind, SubscriptionMode, SubscriptionReviewSummary, SubscriptionRun,
};
use rd_db::NewSubscription;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::{AppState, error::ApiError};

mod caps;
mod input;
mod items;
mod reach;
mod remote_job;
mod request;
mod requeue;
mod scripts;

pub(crate) use caps::fetch_caps;
pub use caps::*;
pub(crate) use input::{sanitize_source_categories, subscription_input};
pub use items::*;
pub use remote_job::*;
pub use request::*;
pub use requeue::*;
use scripts::*;

/// Longest name and URL accepted.
const MAX_NAME: usize = 200;
const MAX_URL: usize = 2_000;
/// Most items and runs one response returns.
const PAGE_LIMIT: i64 = 200;
const DEFAULT_ITEM_PAGE_LIMIT: i64 = 50;

/// How many rows a listing returns.
#[derive(Debug, Deserialize, IntoParams)]
pub struct PageQuery {
    /// Newest rows to return, 1 to 200; 200 when left out. A value outside is brought to the
    /// nearest bound.
    #[serde(default)]
    #[param(minimum = 1, maximum = 200)]
    pub limit: Option<i64>,
}

impl PageQuery {
    fn limit(&self) -> i64 {
        self.limit.unwrap_or(PAGE_LIMIT).clamp(1, PAGE_LIMIT)
    }
}

/// Server-side item archive filter.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SubscriptionItemFilter {
    #[default]
    Pending,
    Queued,
    Dismissed,
    Skipped,
    All,
}

/// Pagination and state selection for the item archive.
#[derive(Debug, Deserialize, IntoParams)]
pub struct SubscriptionItemPageQuery {
    #[serde(default)]
    pub state: SubscriptionItemFilter,
    /// Items of one page, 1 to 200; 50 when left out. A value outside is brought to the nearest
    /// bound.
    #[serde(default)]
    #[param(minimum = 1, maximum = 200)]
    pub limit: Option<i64>,
    /// Items to skip first; a negative value skips none.
    #[serde(default)]
    #[param(minimum = 0)]
    pub offset: Option<i64>,
    /// Only items found at or before this moment (RD-1250-13): the `newest_discovered_at` of
    /// an earlier read, so paging a list held still under the reader shows no hit found since.
    #[serde(default)]
    pub until: Option<rd_core::Timestamp>,
}

impl SubscriptionItemPageQuery {
    fn state(&self) -> Option<SubscriptionItemState> {
        match self.state {
            SubscriptionItemFilter::Pending => Some(SubscriptionItemState::Pending),
            SubscriptionItemFilter::Queued => Some(SubscriptionItemState::Queued),
            SubscriptionItemFilter::Dismissed => Some(SubscriptionItemState::Dismissed),
            SubscriptionItemFilter::Skipped => Some(SubscriptionItemState::Skipped),
            SubscriptionItemFilter::All => None,
        }
    }

    fn limit(&self) -> i64 {
        self.limit
            .unwrap_or(DEFAULT_ITEM_PAGE_LIMIT)
            .clamp(1, PAGE_LIMIT)
    }

    fn offset(&self) -> i64 {
        self.offset.unwrap_or_default().max(0)
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/subscriptions",
    tag = "subscriptions",
    responses((status = 200, body = Vec<Subscription>))
)]
pub async fn list_subscriptions(
    State(state): State<AppState>,
) -> Result<Json<Vec<Subscription>>, ApiError> {
    Ok(Json(state.database.list_subscriptions().await?))
}

#[utoipa::path(
    post,
    path = "/api/v1/subscriptions",
    tag = "subscriptions",
    request_body = SubscriptionRequest,
    responses(
        (status = 201, body = Subscription),
        (status = 400, body = crate::error::ErrorBody),
        (status = 403, body = crate::error::ErrorBody),
        (status = 422, body = crate::error::ErrorBody)
    )
)]
pub async fn create_subscription(
    State(state): State<AppState>,
    granted: Option<axum::Extension<crate::auth::Granted>>,
    audit: crate::audit::AuditContext,
    Json(mut request): Json<SubscriptionRequest>,
) -> Result<(StatusCode, Json<Subscription>), ApiError> {
    require_admin_for_script(
        granted.as_ref().map(|axum::Extension(granted)| granted),
        &[request.kind],
    )?;
    crate::indexer_handlers::take_over(&state, &mut request).await?;
    // Validated before the key is minted, so a rejected request leaves nothing behind.
    let checked = subscription_input(&request, None)?;
    ensure_script_exists(&state, &checked).await?;
    // A value that was sent wins; without one the subscription's own address decides
    // (RD-1660-04), and what was decided is in the answer.
    if request.allow_local_network.is_none() {
        let internet = state.scheduler.remote_address_policy(false);
        request.allow_local_network = Some(
            reach::allowed_by_address(
                checked.kind,
                &checked.url,
                &internet,
                &rd_http::SystemLookup,
                reach::LOOKUP_DEADLINE,
            )
            .await,
        );
    }
    let secret_ref =
        crate::config_fields::store_optional(&state.secrets, request.api_key.clone()).await?;
    let input = subscription_input(&request, secret_ref.clone())?;
    match state.database.create_subscription(input).await {
        Ok(created) => {
            let involved = created.kind == SubscriptionKind::Script;
            audit_script_change(&state, &audit, &created, "created", involved).await;
            Ok((StatusCode::CREATED, Json(created)))
        }
        Err(error) => {
            // A reference nothing points at would never be cleaned up.
            crate::config_fields::cleanup_secrets(&state.secrets, [secret_ref]).await;
            Err(error.into())
        }
    }
}

/// Whether an edit removes the stored key, or an error when it has to be entered again: the key
/// belongs to the kind and the server it was entered for (RD-1650-08). A kind that takes no key
/// has no field to enter it in, so there it goes with the old address.
fn clears_key(
    before: &Subscription,
    next: &rd_db::NewSubscription,
    request: &SubscriptionRequest,
) -> Result<bool, ApiError> {
    let moved = before.kind != next.kind
        || CredentialAddress::from_url(&before.url) != CredentialAddress::from_url(&next.url);
    let takes_key = matches!(
        next.kind,
        SubscriptionKind::Indexer | SubscriptionKind::GitRelease
    );
    let clear = request.clear_api_key || (moved && !takes_key);
    let entered = request
        .api_key
        .as_deref()
        .is_some_and(|key| !key.trim().is_empty());
    require_credentials(
        moved,
        &[EditedCredential {
            field: "api_key",
            stored: before.secret_ref.is_some(),
            answered: entered || clear,
        }],
    )?;
    Ok(clear)
}

#[utoipa::path(
    put,
    path = "/api/v1/subscriptions/{id}",
    tag = "subscriptions",
    params(("id" = SubscriptionId, Path)),
    request_body = SubscriptionRequest,
    responses(
        (status = 200, body = Subscription),
        (status = 400, body = crate::error::ErrorBody),
        (status = 403, body = crate::error::ErrorBody),
        (status = 404, body = crate::error::ErrorBody),
        (status = 422, body = crate::error::ErrorBody)
    )
)]
pub async fn update_subscription(
    State(state): State<AppState>,
    granted: Option<axum::Extension<crate::auth::Granted>>,
    audit: crate::audit::AuditContext,
    Path(id): Path<SubscriptionId>,
    Json(mut request): Json<SubscriptionRequest>,
) -> Result<Json<Subscription>, ApiError> {
    // The stored kind counts too: turning a script into a feed changes a script subscription.
    let before = state.database.subscription(id).await?;
    let stored = before.as_ref().map(|subscription| subscription.kind);
    require_admin_for_script(
        granted.as_ref().map(|axum::Extension(granted)| granted),
        &[Some(request.kind), stored]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>(),
    )?;
    crate::indexer_handlers::take_over(&state, &mut request).await?;
    // Left out, the stored value stays, also when the address moves (RD-1660-04).
    request.allow_local_network = request
        .allow_local_network
        .or_else(|| before.as_ref().map(|before| before.allow_local_network));
    let checked = subscription_input(&request, None)?;
    ensure_script_exists(&state, &checked).await?;
    let clear_key = match &before {
        Some(before) => clears_key(before, &checked, &request)?,
        None => false,
    };
    let minted =
        crate::config_fields::store_optional(&state.secrets, request.api_key.clone()).await?;
    let input = subscription_input(&request, minted.clone())?;
    match state
        .database
        .replace_subscription(id, input, clear_key)
        .await
    {
        Ok((updated, orphan)) => {
            // Only the reference this edit replaced or cleared is dropped; an unchanged key
            // survives a form that did not resend it.
            crate::config_fields::cleanup_secrets(&state.secrets, [orphan]).await;
            let involved = updated.kind == SubscriptionKind::Script
                || stored == Some(SubscriptionKind::Script);
            audit_script_change(&state, &audit, &updated, "updated", involved).await;
            Ok(Json(updated))
        }
        Err(error) => {
            crate::config_fields::cleanup_secrets(&state.secrets, [minted]).await;
            Err(not_found(error))
        }
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/subscriptions/{id}/enable",
    tag = "subscriptions",
    params(("id" = SubscriptionId, Path)),
    responses(
        (status = 200, body = Subscription),
        (status = 403, body = crate::error::ErrorBody),
        (status = 404, body = crate::error::ErrorBody)
    )
)]
pub async fn enable_subscription(
    State(state): State<AppState>,
    granted: Option<axum::Extension<crate::auth::Granted>>,
    Path(id): Path<SubscriptionId>,
) -> Result<Json<Subscription>, ApiError> {
    require_admin_for_stored_script(
        &state,
        granted.as_ref().map(|axum::Extension(granted)| granted),
        id,
    )
    .await?;
    state
        .database
        .set_subscription_enabled(id, true)
        .await
        .map(Json)
        .map_err(not_found)
}

#[utoipa::path(
    post,
    path = "/api/v1/subscriptions/{id}/disable",
    tag = "subscriptions",
    params(("id" = SubscriptionId, Path)),
    responses(
        (status = 200, body = Subscription),
        (status = 403, body = crate::error::ErrorBody),
        (status = 404, body = crate::error::ErrorBody)
    )
)]
pub async fn disable_subscription(
    State(state): State<AppState>,
    granted: Option<axum::Extension<crate::auth::Granted>>,
    Path(id): Path<SubscriptionId>,
) -> Result<Json<Subscription>, ApiError> {
    require_admin_for_stored_script(
        &state,
        granted.as_ref().map(|axum::Extension(granted)| granted),
        id,
    )
    .await?;
    state
        .database
        .set_subscription_enabled(id, false)
        .await
        .map(Json)
        .map_err(not_found)
}

#[utoipa::path(
    delete,
    path = "/api/v1/subscriptions/{id}",
    tag = "subscriptions",
    params(("id" = SubscriptionId, Path)),
    responses((status = 204), (status = 404, body = crate::error::ErrorBody))
)]
pub async fn delete_subscription(
    State(state): State<AppState>,
    Path(id): Path<SubscriptionId>,
) -> Result<StatusCode, ApiError> {
    let secret_ref = state
        .database
        .delete_subscription(id)
        .await
        .map_err(not_found)?;
    crate::config_fields::cleanup_secrets(&state.secrets, [secret_ref]).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Lists one state-filtered page of a subscription's items.
///
/// `password` is there for a session and a token with `api:queue`; every other token reads in
/// `has_password` whether one is set, and titles and addresses without the password of a
/// `{{password}}` marker (RD-1640-03), an address as scheme, host and file name (RD-1650-28).
#[utoipa::path(
    get,
    path = "/api/v1/subscriptions/{id}/items/page",
    tag = "subscriptions",
    params(("id" = SubscriptionId, Path), SubscriptionItemPageQuery),
    responses(
        (status = 200, body = SubscriptionItemPage),
        (status = 404, body = crate::error::ErrorBody)
    )
)]
pub async fn list_subscription_item_page(
    State(state): State<AppState>,
    granted: Option<Extension<Granted>>,
    Path(id): Path<SubscriptionId>,
    Query(page): Query<SubscriptionItemPageQuery>,
) -> Result<Json<SubscriptionItemPage>, ApiError> {
    if state.database.subscription(id).await?.is_none() {
        return Err(ApiError::not_found(
            "subscription.not_found",
            "Subscription not found",
        ));
    }
    let database = &state.database;
    let (filter, limit, offset, until) = (page.state(), page.limit(), page.offset(), page.until);
    let items = if caller_reads_archive_passwords(granted) {
        database
            .subscription_item_page_until(id, filter, limit, offset, until)
            .await?
    } else {
        database
            .subscription_item_page_without_passwords(id, filter, limit, offset, until)
            .await?
    };
    Ok(Json(items))
}

/// Pending review counts for all configured indexer subscriptions.
#[utoipa::path(
    get,
    path = "/api/v1/subscriptions/review-summary",
    tag = "subscriptions",
    responses((status = 200, body = SubscriptionReviewSummary))
)]
pub async fn subscription_review_summary(
    State(state): State<AppState>,
) -> Result<Json<SubscriptionReviewSummary>, ApiError> {
    Ok(Json(state.database.subscription_review_summary().await?))
}

#[utoipa::path(
    get,
    path = "/api/v1/subscriptions/{id}/runs",
    tag = "subscriptions",
    params(("id" = SubscriptionId, Path), PageQuery),
    responses((status = 200, body = Vec<SubscriptionRun>))
)]
pub async fn list_subscription_runs(
    State(state): State<AppState>,
    Path(id): Path<SubscriptionId>,
    Query(page): Query<PageQuery>,
) -> Result<Json<Vec<SubscriptionRun>>, ApiError> {
    Ok(Json(
        state.database.subscription_runs(id, page.limit()).await?,
    ))
}

/// Polls one subscription immediately, outside its schedule.
#[utoipa::path(
    post,
    path = "/api/v1/subscriptions/{id}/poll",
    tag = "subscriptions",
    params(("id" = SubscriptionId, Path)),
    responses(
        (status = 202),
        (status = 403, body = crate::error::ErrorBody),
        (status = 404, body = crate::error::ErrorBody)
    )
)]
pub async fn poll_subscription(
    State(state): State<AppState>,
    granted: Option<axum::Extension<crate::auth::Granted>>,
    Path(id): Path<SubscriptionId>,
) -> Result<StatusCode, ApiError> {
    let Some(subscription) = state.database.subscription(id).await? else {
        return Err(ApiError::not_found(
            "subscription.not_found",
            "Subscription not found",
        ));
    };
    // "Check now" on a script subscription runs the script: the route costs `api:queue`, the
    // script costs `api:admin` (RD-130-19).
    require_admin_for_script(
        granted.as_ref().map(|axum::Extension(granted)| granted),
        &[subscription.kind],
    )?;
    // Spawned rather than awaited: a poll contacts somebody else's server and can take the
    // configured timeout, which is far longer than a request should hold a connection.
    let service = state.intake.subscriptions.clone();
    tokio::spawn(async move {
        if let Err(error) = service.poll_now(id).await {
            tracing::warn!(%error, "manual subscription poll failed");
        }
    });
    Ok(StatusCode::ACCEPTED)
}

/// Maps the store's "not found" bail onto a coded 404.
fn not_found(error: anyhow::Error) -> ApiError {
    crate::error_codes::store_not_found(error, "subscription.not_found", "Subscription not found")
}
