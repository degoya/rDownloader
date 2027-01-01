//! The `queue` mode: listing what is still being worked on, and acting on one slot.

use std::collections::{HashMap, HashSet};

use axum::response::Response;
use rd_core::{DownloadFile, DownloadPackage};

use super::{SabQuery, error, json, map, ok};
use crate::{AppState, dto::DownloadBulkAction};

pub(crate) async fn handle(state: &AppState, query: &SabQuery) -> Response {
    match query.name.as_deref() {
        Some("delete") => delete(state, query).await,
        Some("pause") => act(state, query, DownloadBulkAction::Pause).await,
        Some("resume") => act(state, query, DownloadBulkAction::Resume).await,
        Some(other) => error(&format!("not implemented: queue/{other}")),
        None => list(state).await,
    }
}

async fn list(state: &AppState) -> Response {
    let Ok(packages) = state.database.list_packages().await else {
        return error("queue unavailable");
    };
    let Ok(downloads) = state.database.list_downloads().await else {
        return error("queue unavailable");
    };
    let Ok(categories) = state.database.list_categories().await else {
        return error("queue unavailable");
    };
    let paused = state.scheduler.queue_pause().await.is_some();
    let totals = totals(&downloads);
    let mut total = 0_u64;
    let mut left = 0_u64;
    let slots: Vec<serde_json::Value> = packages
        .iter()
        .filter(|package| in_queue(package))
        .enumerate()
        .map(|(index, package)| {
            let counted = totals.get(&package.id).copied().unwrap_or_default();
            total += counted.bytes;
            left += counted.bytes.saturating_sub(counted.done);
            slot(index, package, map::category(package, &categories), counted)
        })
        .collect();
    json(serde_json::json!({
        "queue": {
            "status": match (paused, slots.is_empty()) {
                (true, _) => "Paused",
                (false, true) => "Idle",
                (false, false) => "Downloading",
            },
            "paused": paused,
            "pause_int": "0",
            "speedlimit": "100",
            "speedlimit_abs": "",
            "noofslots": slots.len(),
            "noofslots_total": slots.len(),
            "limit": 0,
            "start": 0,
            "version": super::REPORTED_VERSION,
            "diskspace1": "1000.00",
            "diskspace2": "1000.00",
            "diskspacetotal1": "1000.00",
            "diskspacetotal2": "1000.00",
            "mb": map::megabytes(total),
            "mbleft": map::megabytes(left),
            "size": map::human_size(total),
            "sizeleft": map::human_size(left),
            "speed": "0",
            "kbpersec": "0.00",
            // No estimate is offered rather than a made-up one: the native API knows the
            // remaining time per download, but the queue-wide figure a client would show
            // here cannot be derived from a snapshot without the current rate.
            "timeleft": "0:00:00",
            "eta": "unknown",
            "slots": slots,
        }
    }))
}

/// A Usenet package that has not reached an end state: a slot of this queue.
fn in_queue(package: &DownloadPackage) -> bool {
    map::is_usenet(package) && !map::is_history(package)
}

fn slot(
    index: usize,
    package: &DownloadPackage,
    category: &str,
    totals: Totals,
) -> serde_json::Value {
    let Totals { bytes, done, .. } = totals;
    let left = bytes.saturating_sub(done);
    let percentage = if bytes == 0 {
        0
    } else {
        ((done as f64 / bytes as f64) * 100.0).round() as u64
    };
    // A job added with `priority=-2`, or paused since, waits with nothing left to start: SABnzbd
    // calls that `Paused`, and a client would otherwise wait for a download that is not coming.
    let status = if package.state == rd_core::PackageState::Queued
        && totals.paused > 0
        && totals.open == 0
    {
        "Paused"
    } else {
        map::queue_status(package)
    };
    serde_json::json!({
        "index": index,
        "nzo_id": map::nzo_id(package),
        "filename": package.name,
        "nzbname": package.name,
        "cat": category,
        "priority": map::priority_word(package.priority),
        "script": package.script.clone().unwrap_or_else(|| "None".to_owned()),
        "unpackopts": "3",
        "status": status,
        "mb": map::megabytes(bytes),
        "mbleft": map::megabytes(left),
        "size": map::human_size(bytes),
        "sizeleft": map::human_size(left),
        "percentage": percentage.to_string(),
        "timeleft": map::time_left(0),
        "eta": "unknown",
        "avg_age": "0d",
        "labels": [],
        "password": "",
    })
}

/// What [`totals`] counts for one package.
#[derive(Clone, Copy, Default)]
struct Totals {
    /// How many bytes it is.
    bytes: u64,
    /// How many of them are committed.
    done: u64,
    /// Files paused.
    paused: usize,
    /// Files queued or under way.
    open: usize,
}

/// Byte totals of every package: how much it is, and how much is committed.
///
/// One pass over the downloads, keyed by package (audit 1.9.1, API-03): summing per package
/// scanned every download once for every package in the queue.
///
/// A row standing by is left out of both sums. A mirror that stood down and a PAR2 recovery
/// volume held back until a repair asks for it (RD-107-04) are bytes nobody is going to
/// fetch, and counting them would report a package as permanently short of its own size.
fn totals(downloads: &[DownloadFile]) -> HashMap<rd_core::PackageId, Totals> {
    use rd_core::DownloadState::{Downloading, Paused, Queued, Resolving, RetryWait, Skipped};
    let mut totals: HashMap<rd_core::PackageId, Totals> = HashMap::new();
    for file in downloads.iter().filter(|file| file.state != Skipped) {
        let entry = totals.entry(file.package_id).or_default();
        entry.bytes += file.total_bytes.map_or(0, rd_core::ByteCount::get);
        entry.done += file.committed_bytes.get();
        match file.state {
            Paused => entry.paused += 1,
            Queued | Resolving | Downloading | RetryWait => entry.open += 1,
            _ => {}
        }
    }
    totals
}

async fn act(state: &AppState, query: &SabQuery, action: DownloadBulkAction) -> Response {
    let Some(id) = query.value.as_deref().and_then(map::package_id) else {
        return error("nzo_id not found");
    };
    match usenet_job(state, id).await {
        Ok(true) => apply_to_package(state, &[id], action).await,
        Ok(false) => error("nzo_id not found"),
        Err(_) => error("queue unavailable"),
    }
}

/// Whether `id` names a Usenet package. One of another kind -- a torrent the qBittorrent
/// adapter added -- is no job of this client's, whatever id it sends (RD-1490-13).
///
/// The one row, not the package table (RD-1560-22).
pub(super) async fn usenet_job(state: &AppState, id: rd_core::PackageId) -> anyhow::Result<bool> {
    Ok(state
        .database
        .get_package(id)
        .await?
        .is_some_and(|package| map::is_usenet(&package)))
}

async fn delete(state: &AppState, query: &SabQuery) -> Response {
    let Some(value) = query.value.as_deref() else {
        return error("nzo_id not found");
    };
    // SABnzbd accepts `value=all` to clear the queue, and clients use it when a user
    // empties the download client from their side.
    let ids: Vec<rd_core::PackageId> = if value.eq_ignore_ascii_case("all") {
        match state.database.list_packages().await {
            Ok(packages) => packages
                .iter()
                .filter(|package| in_queue(package))
                .map(|package| package.id)
                .collect(),
            Err(_) => return error("queue unavailable"),
        }
    } else {
        let Some(id) = map::package_id(value) else {
            return error("nzo_id not found");
        };
        match usenet_job(state, id).await {
            Ok(true) => vec![id],
            Ok(false) => return error("nzo_id not found"),
            Err(_) => return error("queue unavailable"),
        }
    };
    if ids.is_empty() {
        return ok();
    }
    // The native removal path, so part files and cancellation behave exactly as they do
    // when the same package is removed from the web interface.
    // Forced: these clients name one item and expect it gone, and their protocols have no
    // way to carry back "it is still running, confirm first".
    match crate::package_handlers::remove_packages(state, ids, true).await {
        Ok(_) => ok(),
        Err(failure) => error(failure.message()),
    }
}

/// Applies a bulk action to every download of the given packages: one package's files read by
/// themselves, more than one from one read of the download list (RD-1560-22).
async fn apply_to_package(
    state: &AppState,
    ids: &[rd_core::PackageId],
    action: DownloadBulkAction,
) -> Response {
    let downloads = match ids {
        [] => return ok(),
        [one] => state.database.downloads_for_package(*one).await,
        _ => state.database.list_downloads().await,
    };
    let Ok(downloads) = downloads else {
        return error("queue unavailable");
    };
    let ids: HashSet<rd_core::PackageId> = ids.iter().copied().collect();
    let targets: Vec<rd_core::DownloadId> = downloads
        .iter()
        .filter(|file| ids.contains(&file.package_id))
        .map(|file| file.id)
        .collect();
    if targets.is_empty() {
        return ok();
    }
    match crate::download_handlers::apply_download_action(state, action, targets).await {
        Ok(_) => ok(),
        Err(failure) => error(failure.message()),
    }
}

pub(crate) async fn pause_all(state: &AppState) -> Response {
    all(state, DownloadBulkAction::Pause).await
}

pub(crate) async fn resume_all(state: &AppState) -> Response {
    all(state, DownloadBulkAction::Resume).await
}

/// Pauses or resumes every Usenet package that has not reached an end state; the torrents
/// and links of the other clients are not this one's to stop.
async fn all(state: &AppState, action: DownloadBulkAction) -> Response {
    let Ok(packages) = state.database.list_packages().await else {
        return error("queue unavailable");
    };
    let ids: Vec<rd_core::PackageId> = packages
        .iter()
        .filter(|package| in_queue(package))
        .map(|package| package.id)
        .collect();
    apply_to_package(state, &ids, action).await
}
