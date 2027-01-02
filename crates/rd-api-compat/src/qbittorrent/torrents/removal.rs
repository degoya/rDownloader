//! `torrents/delete`: an application takes a torrent away, its files with it where it may
//! (RD-1780-01).

use super::*;

/// Whether the settings let an application remove a finished torrent with its files.
///
/// # Errors
///
/// `503` when the settings cannot be read: neither answer would be known to be right.
pub(super) async fn removal_allowed(state: &AppState) -> Result<bool, Box<Response>> {
    match rd_api_core::settings_store::read_settings(state).await {
        Ok(settings) => Ok(settings.client_torrent_removal),
        Err(error) => {
            tracing::warn!(
                error = error.message(),
                "the qBittorrent adapter could not read the settings"
            );
            Err(Box::new(
                axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response(),
            ))
        }
    }
}

/// `deleteFiles=true` takes the files of a finished torrent only when an application handed it
/// over and the settings allow it; any other finished torrent loses its row and keeps its files.
/// What an unfinished torrent wrote goes with it (RD-1400-06). Without `deleteFiles` every file
/// stays.
///
/// A torrent that still seeds or is being post-processed is refused, and the wish is not kept:
/// Sonarr and Radarr ask again by themselves, and by then it may be over.
pub(crate) async fn delete(
    State(state): State<AppState>,
    audit: rd_api_core::audit::AuditContext,
    Query(query): Query<TorrentQuery>,
    body: String,
) -> Response {
    let form = form(&body);
    let views = match views(&state, &wanted(&query, &form)).await {
        Ok(views) => views,
        Err(unavailable) => return *unavailable,
    };
    if views.is_empty() {
        return ok();
    }
    let delete_files = query
        .delete_files
        .as_deref()
        .or_else(|| form.get("deleteFiles").map(String::as_str))
        .is_some_and(|value| value.eq_ignore_ascii_case("true") || value == "1");
    let with_finished_files = if delete_files {
        match removal_allowed(&state).await {
            Ok(allowed) => allowed,
            Err(unavailable) => return *unavailable,
        }
    } else {
        false
    };
    let (handed_over, others): (Vec<_>, Vec<_>) = views
        .iter()
        .partition(|view| with_finished_files && view.handed_over && map::is_loaded(view));

    let mut refusal = None;
    for view in handed_over {
        let id = view.package.id;
        if let Err(error) =
            crate::package_handlers::remove_handed_over_package(&state, &audit, id).await
        {
            tracing::info!(
                package_id = %id,
                error = error.message(),
                "a finished torrent was not removed for the application that handed it over"
            );
            refusal = Some(error);
        }
    }
    let ids: Vec<rd_core::PackageId> = others.iter().map(|view| view.package.id).collect();
    if !ids.is_empty() {
        // Forced: these clients name one item and expect it gone, and their protocols have no
        // way to carry back "it is still running, confirm first". The failure is not forced,
        // though: a removal that did not happen used to be answered with `Ok.`, and the client
        // then struck the item off and never asked again.
        let removal = if delete_files {
            crate::package_handlers::remove_packages_and_unfinished_data(&state, ids.clone()).await
        } else {
            crate::package_handlers::remove_packages(&state, ids.clone(), true).await
        };
        if let Err(error) = removal {
            tracing::warn!(?ids, error = error.message(), "qBittorrent removal failed");
            refusal = Some(error);
        }
    }
    refusal.map_or_else(ok, |error| failed(error.message()))
}
