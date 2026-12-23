//! The LinkGrabber's batches and single links: listing, removing and enqueueing one.

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
};
use rd_api_core::extract::{Json, Path};
use rd_api_core::list_bounds::total_header;
use rd_core::CandidateId;
use rd_db::StoreErrorKind;

use crate::{
    ApiError, AppState,
    dto::{MessageResponse, PageQuery},
};

/// Every capture batch, newest first; `limit`/`offset` cut a page out of that order (API-15).
#[utoipa::path(get, path = "/api/v1/collector/batches", tag = "collector", params(PageQuery), responses((status = 200, body = [rd_core::CollectorBatch], headers(("x-total-count" = u64, description = "How many rows the whole list holds; sent only when `limit` or `offset` asked for a page"))), (status = 400)))]
pub async fn list_batches(
    State(state): State<AppState>,
    rd_api_core::list_bounds::Page(page): rd_api_core::list_bounds::Page,
) -> Result<(HeaderMap, Json<Vec<rd_core::CollectorBatch>>), ApiError> {
    let Some(window) = page.window()? else {
        return Ok((
            HeaderMap::new(),
            Json(state.database.list_collector_batches().await?),
        ));
    };
    let (offset, limit) = window.rows();
    let (batches, total) = state.database.collector_batches_page(offset, limit).await?;
    Ok((total_header(Some(window), total), Json(batches)))
}

/// Every link not yet enqueued, in package and link order; `limit`/`offset` cut a page out of
/// that order (API-15).
#[utoipa::path(get, path = "/api/v1/collector/candidates", tag = "collector", params(PageQuery), responses((status = 200, body = [rd_core::LinkCandidate], headers(("x-total-count" = u64, description = "How many rows the whole list holds; sent only when `limit` or `offset` asked for a page"))), (status = 400)))]
pub async fn list_candidates(
    State(state): State<AppState>,
    rd_api_core::list_bounds::Page(page): rd_api_core::list_bounds::Page,
) -> Result<(HeaderMap, Json<Vec<rd_core::LinkCandidate>>), ApiError> {
    let Some(window) = page.window()? else {
        return Ok((
            HeaderMap::new(),
            Json(state.database.list_candidates().await?),
        ));
    };
    let (offset, limit) = window.rows();
    let (candidates, total) = state.database.candidates_page(offset, limit).await?;
    Ok((total_header(Some(window), total), Json(candidates)))
}

#[utoipa::path(delete, path = "/api/v1/collector/candidates/{id}", tag = "collector", params(("id" = rd_core::CandidateId, Path)), responses((status = 200, body = MessageResponse), (status = 404), (status = 409)))]
pub async fn delete_candidate(
    State(state): State<AppState>,
    Path(id): Path<rd_core::CandidateId>,
) -> Result<Json<MessageResponse>, ApiError> {
    state
        .database
        .delete_candidate(id)
        .await
        .map_err(|error| match rd_db::store_kind(&error) {
            Some(StoreErrorKind::NotFound) => {
                ApiError::not_found("collector.candidate_not_found", "Link not found")
            }
            Some(StoreErrorKind::Busy) => ApiError::conflict(
                "collector.candidate_busy",
                "Link is being enqueued and cannot be deleted",
            ),
            _ => error.into(),
        })?;
    crate::torrent_intake::prune_checked_torrents(&state).await;
    Ok(Json(MessageResponse::new(
        "collector.candidate_removed",
        "Link removed from the LinkGrabber",
    )))
}

#[utoipa::path(delete, path = "/api/v1/collector/candidates", tag = "collector", responses((status = 200, body = MessageResponse)))]
pub async fn delete_candidates(
    State(state): State<AppState>,
) -> Result<Json<MessageResponse>, ApiError> {
    let count = state.database.delete_candidates().await?;
    crate::torrent_intake::prune_checked_torrents(&state).await;
    Ok(Json(
        MessageResponse::new(
            "collector.candidates_removed",
            format!("{count} link(s) removed from the LinkGrabber"),
        )
        .with_count(count),
    ))
}

#[utoipa::path(post, path = "/api/v1/collector/candidates/{id}/enqueue", tag = "collector", params(("id" = String, Path)), responses((status = 201, body = rd_core::DownloadPackage), (status = 409)))]
pub async fn enqueue_candidate(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<rd_core::DownloadPackage>), ApiError> {
    let id = crate::error_codes::parse_id::<CandidateId>(&id)?;
    let candidate =
        state.database.get_candidate(id).await?.ok_or_else(|| {
            ApiError::not_found("collector.candidate_not_found", "Link not found")
        })?;
    // `LinkCandidateState::ENQUEUEABLE` is the one list; the package path builds its SQL from
    // the same constant. The two used to disagree — a single `unsupported` link was refused
    // while the same link inside a package went through.
    if !candidate.state.is_enqueueable() {
        return Err(ApiError::conflict(
            "collector.candidate_not_enqueueable",
            "This link has already been enqueued or is being processed",
        ));
    }
    // A single link becomes its own package (moved out of its group first).
    let package = state
        .database
        .move_candidates(
            vec![id],
            rd_db::MoveTarget::New {
                name: single_link_package_name(
                    &candidate.url,
                    candidate.file_name.as_deref(),
                    candidate.media.as_ref(),
                ),
            },
        )
        .await?;
    let created =
        crate::collector_enqueue::enqueue_package(&state, package.id, false, None).await?;
    Ok((StatusCode::CREATED, Json(created.package)))
}

/// The name of the package a single queued link gets; it doubles as the folder name.
///
/// A media link is named after where it comes from — its playlist, else its site
/// (`facebook.com`, `dumpert.nl`) — as the LinkGrabber groups it: its title already names the
/// file, and a long post text as the folder too left yt-dlp no room on Windows (owner report,
/// 2026-10-23). Any other link is named after its file, without the extensions.
fn single_link_package_name(
    url: &url::Url,
    file_name: Option<&str>,
    media: Option<&rd_core::MediaInfo>,
) -> String {
    if let Some(media) = media {
        return media
            .playlist_title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map_or_else(
                || rd_core::host_key(url.host_str().unwrap_or("Link")),
                str::to_owned,
            );
    }
    file_name.map_or_else(
        || url.host_str().unwrap_or("Link").to_owned(),
        rd_files::package_name_from_file_name,
    )
}

#[cfg(test)]
mod tests {
    use super::single_link_package_name;

    fn media(playlist_title: Option<&str>) -> rd_core::MediaInfo {
        rd_core::MediaInfo {
            title: "\"Three... two... one... GO!\" a very long post text".to_owned(),
            duration_seconds: None,
            uploader: None,
            thumbnail: None,
            page_url: "https://www.facebook.com/reel/1".parse().expect("url"),
            variants: Vec::new(),
            selected: "best".to_owned(),
            upload_date: None,
            extractor: None,
            video_id: None,
            playlist_title: playlist_title.map(str::to_owned),
            playlist_limit: None,
        }
    }

    #[test]
    fn a_media_link_is_named_after_its_site_not_its_title() {
        let url = "https://www.facebook.com/reel/1119285790588420"
            .parse()
            .expect("url");
        let file = Some("_Three... two... one... GO!_ a very long post text.mp4");
        assert_eq!(
            single_link_package_name(&url, file, Some(&media(None))),
            "facebook.com"
        );
        assert_eq!(
            single_link_package_name(&url, file, Some(&media(Some("Puppies")))),
            "Puppies"
        );
    }

    #[test]
    fn any_other_link_is_named_after_its_file() {
        let url = "https://example.com/files/backup.tar.gz"
            .parse()
            .expect("url");
        assert_eq!(
            single_link_package_name(&url, Some("backup.tar.gz"), None),
            "backup"
        );
        assert_eq!(single_link_package_name(&url, None, None), "example.com");
    }
}
