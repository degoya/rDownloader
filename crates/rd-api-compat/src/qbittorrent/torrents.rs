//! The `torrents/*` endpoints: listing, inspecting, adding and acting on torrents.

use axum::{
    extract::{Multipart, Query, State},
    response::{IntoResponse, Response},
};

use super::{TorrentQuery, map, ok};
use crate::{AppState, dto::DownloadBulkAction};

mod adding;
mod priorities;
mod views;

pub(crate) use adding::*;
pub(crate) use priorities::*;
use views::{Wanted, views, wanted};

/// Form fields of a `POST`, which is where qBittorrent clients put their parameters.
///
/// The query string is the documented spelling and the form body is what clients actually
/// send, so every action reads both. Only looking at the query made `delete` a no-op for a
/// real client while every hand-written request still worked.
pub(crate) fn form(body: &str) -> std::collections::HashMap<String, String> {
    url::form_urlencoded::parse(body.as_bytes())
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect()
}

pub(crate) async fn info(
    State(state): State<AppState>,
    Query(query): Query<TorrentQuery>,
) -> Response {
    let views = match views(&state, &Wanted::All).await {
        Ok(views) => views,
        Err(unavailable) => return *unavailable,
    };
    let mut slots = Vec::with_capacity(views.len());
    for view in views.iter().filter(|view| matches_filter(view, &query)) {
        slots.push(entry(view, without_peers(&state, view).await));
    }
    axum::Json(slots).into_response()
}

/// Whether a downloading torrent has nobody to load from: qBittorrent calls that `stalledDL`, and
/// Sonarr and Radarr make their warning of that word alone (RD-1400-06).
async fn without_peers(state: &AppState, view: &map::TorrentView) -> bool {
    if view.download.state != rd_core::DownloadState::Downloading {
        return false;
    }
    match state.queue.torrent.aggregate_stats(view.download.id).await {
        Ok(stats) => is_stalled(&stats),
        Err(error) => {
            tracing::debug!(download_id = %view.download.id, %error, "no live figures of a torrent");
            false
        }
    }
}

/// A torrent whose data is still being checked asks nobody yet, so it is not stalled.
fn is_stalled(stats: &rd_core::TorrentAggregateStats) -> bool {
    stats.live && !stats.checking && stats.peer_count == 0 && stats.download_bps == 0
}

/// Applies the `category` and `filter` narrowing a client asks for.
fn matches_filter(view: &map::TorrentView, query: &TorrentQuery) -> bool {
    if let Some(filter) = query.filter.as_deref() {
        let finished = map::is_finished(&view.package);
        let matches = match filter {
            "completed" => finished,
            "downloading" => !finished,
            // Everything else — `all`, `paused`, `resumed`, `stalled` and the rest — is
            // answered with the full list rather than a guess at our equivalent.
            _ => true,
        };
        if !matches {
            return false;
        }
    }
    // qBittorrent's reading: no `category` parameter means any category, and an empty one
    // means the torrents that have none. Case-insensitive because `add` resolves the name
    // that way, so a client asking for `TV` finds what it queued under `tv`.
    query
        .category
        .as_deref()
        .is_none_or(|category| category.eq_ignore_ascii_case(category_of(view)))
}

/// The category name of a torrent, or the empty string qBittorrent uses for "none".
fn category_of(view: &map::TorrentView) -> &str {
    &view.category
}

fn entry(view: &map::TorrentView, without_peers: bool) -> serde_json::Value {
    let total = view.download.total_bytes.map_or(0, rd_core::ByteCount::get);
    let done = view.download.committed_bytes.get();
    let paths = map::content_paths(view);
    serde_json::json!({
        "hash": view.hash,
        "name": view.package.name,
        "size": total,
        "total_size": total,
        "completed": done,
        "downloaded": done,
        "uploaded": 0,
        "progress": map::progress(&view.download),
        "eta": 8_640_000,
        "state": map::state(&view.package, &view.download, without_peers),
        "category": category_of(view),
        "tags": "",
        "save_path": paths.save_path,
        "content_path": paths.content_path,
        // qBittorrent's folder for incomplete downloads, empty while it is not in use; a
        // torrent here is written where it ends up (`app/preferences`: `temp_path_enabled`).
        "download_path": "",
        "dlspeed": 0,
        "upspeed": 0,
        "priority": 0,
        "num_seeds": 0,
        "num_leechs": 0,
        "ratio": 0.0,
        "seq_dl": false,
        "f_l_piece_prio": false,
        "force_start": false,
        "super_seeding": false,
        "auto_tmm": false,
        "time_active": 0,
        "seeding_time": 0,
        "added_on": view.package.created_at.unix_seconds(),
        "completion_on": if map::is_finished(&view.package) {
            view.package.created_at.unix_seconds()
        } else {
            0
        },
        "amount_left": total.saturating_sub(done),
    })
}

pub(crate) async fn properties(
    State(state): State<AppState>,
    Query(query): Query<TorrentQuery>,
) -> Response {
    let views = match views(&state, &wanted(&query, &form(""))).await {
        Ok(views) => views,
        Err(unavailable) => return *unavailable,
    };
    let Some(view) = views.first() else {
        return not_found();
    };
    let total = view.download.total_bytes.map_or(0, rd_core::ByteCount::get);
    axum::Json(serde_json::json!({
        "save_path": map::content_paths(view).save_path,
        "download_path": "",
        "creation_date": view.package.created_at.unix_seconds(),
        "piece_size": 0,
        "comment": "",
        "total_wasted": 0,
        "total_uploaded": 0,
        "total_downloaded": view.download.committed_bytes.get(),
        "total_size": total,
        "up_limit": -1,
        "dl_limit": -1,
        "time_elapsed": 0,
        "seeding_time": 0,
        "nb_connections": 0,
        "share_ratio": 0.0,
        "addition_date": view.package.created_at.unix_seconds(),
        "is_private": false,
    }))
    .into_response()
}

pub(crate) async fn files(
    State(state): State<AppState>,
    Query(query): Query<TorrentQuery>,
) -> Response {
    let views = match views(&state, &wanted(&query, &form(""))).await {
        Ok(views) => views,
        Err(unavailable) => return *unavailable,
    };
    let Some(view) = views.first() else {
        return not_found();
    };
    let job = match state
        .database
        .download_torrent_state(view.download.id)
        .await
    {
        Ok(Some(job)) => job,
        Ok(None) => return axum::Json(Vec::<serde_json::Value>::new()).into_response(),
        // Not an empty file list: a client would read it as a torrent without files (API-13).
        Err(error) => return unavailable(&error),
    };
    // Resolved through the same evaluator the native API and the UI use, so the selection
    // a client sees is the one the review step actually produced — including files an
    // exclusion pattern removed rather than only the explicitly unchecked ones.
    let files: Vec<serde_json::Value> = job
        .metadata
        .as_ref()
        .map(|metadata| {
            rd_core::resolve_plan(metadata, &job.plan)
                .files
                .iter()
                .map(|file| {
                    serde_json::json!({
                        "index": file.index,
                        "name": file.path.join("/"),
                        "size": file.length.get(),
                        "progress": map::progress(&view.download),
                        // A deselected file reports qBittorrent's "do not download"
                        // priority, which is how a client learns it will not arrive.
                        "priority": u8::from(file.included),
                        "is_seed": false,
                        "piece_range": [0, 0],
                        "availability": 0.0,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    axum::Json(files).into_response()
}

pub(crate) async fn categories(State(state): State<AppState>) -> Response {
    let categories = match state.database.list_categories().await {
        Ok(categories) => categories,
        // An empty map tells the client its categories are gone, and it creates them again.
        Err(error) => return unavailable(&error),
    };
    let mut map = serde_json::Map::new();
    for category in categories {
        map.insert(
            category.name.clone(),
            serde_json::json!({ "name": category.name, "savePath": "" }),
        );
    }
    axum::Json(serde_json::Value::Object(map)).into_response()
}

/// `503` for a store that could not be read, with the cause in the log (audit 1.9.1, API-13).
fn unavailable(error: &anyhow::Error) -> Response {
    tracing::warn!(
        error = %format!("{error:#}"),
        "the qBittorrent adapter could not read the store"
    );
    axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response()
}

/// Categories are configured in the application, not by a download client.
///
/// Answering `Ok.` rather than failing: a client creates its category on connect and treats
/// a refusal as a broken server, while the routing rules decide where files land anyway.
pub(crate) async fn create_category() -> Response {
    ok()
}

pub(crate) async fn set_category() -> Response {
    ok()
}

pub(crate) async fn pause(
    State(state): State<AppState>,
    Query(query): Query<TorrentQuery>,
    body: String,
) -> Response {
    act(&state, &query, &body, DownloadBulkAction::Pause).await
}

pub(crate) async fn resume(
    State(state): State<AppState>,
    Query(query): Query<TorrentQuery>,
    body: String,
) -> Response {
    act(&state, &query, &body, DownloadBulkAction::Resume).await
}

async fn act(
    state: &AppState,
    query: &TorrentQuery,
    body: &str,
    action: DownloadBulkAction,
) -> Response {
    let views = match views(state, &wanted(query, &form(body))).await {
        Ok(views) => views,
        Err(unavailable) => return *unavailable,
    };
    let targets: Vec<rd_core::DownloadId> = views.iter().map(|view| view.download.id).collect();
    if targets.is_empty() {
        return ok();
    }
    // `apply_download_action` reports a per-file refusal inside its answer rather than as an
    // error, so a run in which nothing at all succeeded still comes back `Ok`. Both readings
    // have to reach the client: Sonarr and Radarr mark an item handled on any 2xx and never
    // return to it, so an `Ok.` after a pause or resume that did nothing loses the item.
    match crate::download_handlers::apply_download_action(state, action, targets.clone()).await {
        Ok(result) if result.affected == 0 => {
            tracing::warn!(
                ?action,
                ids = ?targets,
                errors = ?result.errors,
                "qBittorrent action applied to nothing"
            );
            failed("The action could not be applied")
        }
        Ok(result) => {
            // Partly applied: the protocol has no shape for "three of five", and the ones
            // that worked must not be undone by a retry, so the client is told it succeeded
            // and the rest is left in the log.
            if !result.errors.is_empty() {
                tracing::warn!(
                    ?action,
                    errors = ?result.errors,
                    "qBittorrent action failed for some torrents"
                );
            }
            ok()
        }
        Err(error) => {
            tracing::warn!(
                ?action,
                ids = ?targets,
                error = error.message(),
                "qBittorrent action refused"
            );
            failed(error.message())
        }
    }
}

pub(crate) async fn delete(
    State(state): State<AppState>,
    Query(query): Query<TorrentQuery>,
    body: String,
) -> Response {
    let form = form(&body);
    let views = match views(&state, &wanted(&query, &form)).await {
        Ok(views) => views,
        Err(unavailable) => return *unavailable,
    };
    let delete_files = query
        .delete_files
        .as_deref()
        .or_else(|| form.get("deleteFiles").map(String::as_str))
        .is_some_and(|value| value.eq_ignore_ascii_case("true") || value == "1");
    let ids: Vec<rd_core::PackageId> = views.iter().map(|view| view.package.id).collect();
    if ids.is_empty() {
        return ok();
    }
    // As in the SABnzbd adapter: the native removal path cancels and cleans up part files.
    // `deleteFiles=true` is not honoured for finished data — deleting files a client has
    // just imported stays a deliberate action inside the application. What an unfinished
    // torrent wrote goes with it (RD-1400-06).
    // Forced: these clients name one item and expect it gone, and their protocols have no
    // way to carry back "it is still running, confirm first".
    // The failure is not forced, though: a removal that did not happen used to be answered
    // with `Ok.`, and the client then struck the item off and never asked again.
    let removal = if delete_files {
        crate::package_handlers::remove_packages_and_unfinished_data(&state, ids.clone()).await
    } else {
        crate::package_handlers::remove_packages(&state, ids.clone(), true).await
    };
    match removal {
        Ok(_) => ok(),
        Err(error) => {
            tracing::warn!(?ids, error = error.message(), "qBittorrent removal failed");
            failed(error.message())
        }
    }
}

/// What the adapter answers when the action itself failed.
///
/// qBittorrent's own API carries nothing but the status code here, and that is what the
/// clients read: any non-2xx means "not done" and they try again, which is exactly the
/// behaviour a failed pause, resume or removal needs. The reason goes in the body, where the
/// module's other failures put it, and in the log.
fn failed(reason: &str) -> Response {
    (
        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
        failure_body(reason),
    )
        .into_response()
}

/// The body [`failed`] answers with: the reason, redacted.
///
/// An error message can quote a signed link or a header it was built from, and this body goes
/// to an automation client and into its log, which is not a place a credential belongs
/// (security audit 2026-09-30).
fn failure_body(reason: &str) -> String {
    rd_core::redact_text(reason)
}

fn not_found() -> Response {
    (axum::http::StatusCode::NOT_FOUND, "Torrent not found").into_response()
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_running_torrent_nobody_answers_is_stalled() {
        let zero = || rd_core::ByteCount::new(0).expect("zero");
        let alone = rd_core::TorrentAggregateStats {
            live: true,
            checking: false,
            progress_bytes: zero(),
            total_bytes: zero(),
            uploaded_bytes: zero(),
            download_bps: 0,
            upload_bps: 0,
            peer_count: 0,
            piece_count: 1,
            pieces_have: 0,
            ratio: 0.0,
            seeded_seconds: 0,
            sampled_at: rd_core::Timestamp::now(),
            session_generation: 1,
        };
        assert!(super::is_stalled(&alone));
        for working in [
            rd_core::TorrentAggregateStats {
                live: false,
                ..alone
            },
            rd_core::TorrentAggregateStats {
                checking: true,
                ..alone
            },
            rd_core::TorrentAggregateStats {
                peer_count: 1,
                ..alone
            },
            rd_core::TorrentAggregateStats {
                download_bps: 125_000,
                ..alone
            },
        ] {
            assert!(!super::is_stalled(&working), "{working:?}");
        }
    }

    /// A refusal quoting a signed link reaches the client without the signature.
    #[test]
    fn a_failure_body_carries_no_credential() {
        let body = super::failure_body(
            "could not reach https://tracker.example/announce?token=s3cr3t-value&x=1",
        );
        assert!(!body.contains("s3cr3t-value"), "{body}");
        assert!(body.contains("tracker.example"), "{body}");
    }
}
