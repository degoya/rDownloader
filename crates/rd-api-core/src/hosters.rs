//! Per-account hoster catalogues served by the account's resolver, and the account a link is
//! written with at its enqueue.

use axum::extract::State;
use rd_core::AccountId;
use url::Url;

use crate::extract::{Json, Path};
use crate::{ApiError, AppState, dto::AccountHostersResponse};

// The cache lives with the scheduler since RD-1540-01, which picks a file's account at its start
// from the same catalogues; these names keep the HTTP layer's callers as they were.
pub use rd_scheduler::hoster_catalogue::{catalogue, forget, supports};

/// The account a link is written with when it is enqueued: the first account that covers its
/// hoster and is not held for it, in the order the dispatch tries them at the start
/// (RD-1540-01) — the hoster's own account first. Every enabled account's catalogue is fetched
/// here, so the start finds them cached.
///
/// The caller lists the accounts, once: an enqueue of many links asks this for each of them,
/// and listing them here read the table once per link.
pub async fn fallback_account(
    state: &AppState,
    accounts: &[rd_core::Account],
    url: &Url,
) -> Option<AccountId> {
    first_free_account(&state.scheduler, accounts, url).await
}

/// [`fallback_account`] for a caller that holds the scheduler but no `AppState`.
pub async fn first_free_account(
    scheduler: &rd_scheduler::SchedulerHandle,
    accounts: &[rd_core::Account],
    url: &Url,
) -> Option<AccountId> {
    let resolvers = scheduler.resolvers();
    for account in accounts.iter().filter(|account| account.enabled) {
        catalogue(&resolvers, account.id).await;
    }
    let hoster = rd_core::hoster_slug(url);
    let candidates = scheduler.covering_accounts(accounts, hoster.as_deref(), url);
    match scheduler.pick_account(&candidates, url, rd_core::Timestamp::now()) {
        rd_scheduler::AccountPick::Account(id) => Some(id),
        // Every one is held: the start waits for the first to be free again.
        rd_scheduler::AccountPick::AllHeld { .. } => candidates.first().copied(),
        rd_scheduler::AccountPick::NoAccount => None,
    }
}

#[utoipa::path(get, path = "/api/v1/accounts/{id}/hosters", tag = "configuration", params(("id" = rd_core::AccountId, Path)), responses((status = 200, body = AccountHostersResponse), (status = 404)))]
pub async fn list_account_hosters(
    State(state): State<AppState>,
    Path(id): Path<AccountId>,
) -> Result<Json<AccountHostersResponse>, ApiError> {
    let account = state
        .database
        .list_accounts()
        .await?
        .into_iter()
        .find(|account| account.id == id)
        .ok_or_else(crate::error_codes::account_not_found)?;
    Ok(Json(AccountHostersResponse {
        account_id: account.id,
        provider: account.provider,
        hosters: catalogue(&state.scheduler.resolvers(), id).await,
    }))
}
