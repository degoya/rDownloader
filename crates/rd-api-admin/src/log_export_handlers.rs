//! The filtered log as a text file (RD-1730-08).
//!
//! Written by the service for the filter, not by the browser from the rows it happens to show,
//! and redacted by the diagnostic bundle's own rules ([`rd_diagnostics::log_export`]).

use axum::{
    body::Body,
    extract::State,
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};
use rd_api_core::extract::Query;
use rd_core::Timestamp;
use rd_diagnostics::log_export::{Head, MAX_ENTRIES, Selection};

use crate::{
    AppState,
    diagnostics_dto::{LogExport, LogExportParams, LogQueryParams, MAX_LOG_PAGE},
    diagnostics_handlers::to_query,
    error::ApiError,
};

/// The names of the filters that are set; see [`Head::filters`] for why not their values.
fn filters_set(params: &LogExportParams) -> Vec<&'static str> {
    [
        ("level", &params.level),
        ("component", &params.component),
        ("code", &params.code),
        ("correlation_id", &params.correlation_id),
        ("search", &params.search),
        ("since", &params.since),
        ("until", &params.until),
    ]
    .into_iter()
    .filter(|(_, value)| value.as_deref().is_some_and(|text| !text.trim().is_empty()))
    .map(|(name, _)| name)
    .collect()
}

/// The export as text, for the download below and for the MCP tool.
pub async fn export_log_text(
    state: &AppState,
    params: LogExportParams,
) -> Result<LogExport, ApiError> {
    let limit = params.limit.unwrap_or(MAX_ENTRIES);
    if limit == 0 || limit > MAX_ENTRIES {
        return Err(ApiError::bad_request(
            "diagnostics.invalid_query",
            "An export holds between 1 and 10000 entries",
        )
        .with_param("field", "limit"));
    }
    let filters = filters_set(&params);
    let mut query = to_query(&LogQueryParams {
        level: params.level,
        component: params.component,
        code: params.code,
        correlation_id: params.correlation_id,
        search: params.search,
        since: params.since,
        until: params.until,
        before_id: None,
        limit: Some(MAX_LOG_PAGE),
    })?;
    let mut selection = Selection::new(limit);
    loop {
        let page = state.database.query_log_records(&query).await?;
        let oldest = page.last().map(|record| record.id);
        let full_page = page.len() as u32 >= query.limit;
        if !selection.take(page) || !full_page {
            break;
        }
        query.before_id = oldest;
    }
    let head = Head {
        application_version: env!("CARGO_PKG_VERSION").to_owned(),
        created_at: Timestamp::now(),
        filters,
    };
    let entries = selection.len() as u64;
    let limit_reached = selection.reached().is_some();
    // Up to sixteen megabytes of text to scrub: not on a thread the queue's futures share.
    let text = tokio::task::spawn_blocking(move || selection.render(&head))
        .await
        .map_err(anyhow::Error::new)?;
    Ok(LogExport {
        entries,
        limit_reached,
        text,
    })
}

/// The filtered log as a text file.
///
/// Every record the filter matches, newest first and ungrouped, redacted by the rules of the
/// diagnostic bundle: credentials, file, server and account names, addresses, links and paths
/// are taken out, and a field outside the allowlist keeps its name and shows `[removed]`. The
/// file holds the newest 10,000 entries and at most 16 MiB of their texts; when a limit cut it
/// off, its head says so.
#[utoipa::path(
    get,
    path = "/api/v1/diagnostics/logs/export",
    tag = "diagnostics",
    params(LogExportParams),
    responses(
        (status = 200, description = "The redacted log as plain text", body = String, content_type = "text/plain"),
        (status = 400, description = "diagnostics.invalid_query")
    )
)]
pub async fn export_log_records(
    State(state): State<AppState>,
    Query(params): Query<LogExportParams>,
) -> Result<Response, ApiError> {
    let export = export_log_text(&state, params).await?;
    let name = format!(
        "rdownloader-log-{}.txt",
        Timestamp::now().strftime("%Y%m%dT%H%M%SZ")
    );
    let disposition = HeaderValue::from_str(&format!("attachment; filename=\"{name}\""))
        .map_err(anyhow::Error::new)?;
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            ),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        Body::from(export.text),
    )
        .into_response())
}
