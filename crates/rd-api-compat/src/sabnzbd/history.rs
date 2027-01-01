//! The `history` mode: packages that reached an end state, and removing one.
//!
//! Since RD-1100-04 the list also carries the packages that left the queue, from the download
//! history, so an automation client still finds an import it missed after the package was
//! cleaned up. Deleting an item hides its history entry from this adapter; the native history
//! keeps it.

use std::collections::HashMap;

use axum::response::Response;
use rd_core::{DownloadPackage, PackageState};

use super::{SabQuery, error, json, map, ok};
use crate::AppState;
use rd_api_core::list_bounds::validate_bulk;

pub(crate) async fn handle(state: &AppState, query: &SabQuery) -> Response {
    match query.name.as_deref() {
        Some("delete") => delete(state, query).await,
        Some(other) => error(&format!("not implemented: history/{other}")),
        None => list(state).await,
    }
}

async fn list(state: &AppState) -> Response {
    let Ok(packages) = state.database.list_packages().await else {
        return error("history unavailable");
    };
    let Ok(downloads) = state.database.list_downloads().await else {
        return error("history unavailable");
    };
    let Ok(categories) = state.database.list_categories().await else {
        return error("history unavailable");
    };
    // Committed bytes per package in one pass over the downloads (audit 1.9.1, API-03), not one
    // pass per finished package.
    let mut committed: HashMap<rd_core::PackageId, u64> = HashMap::new();
    let mut failures: HashMap<rd_core::PackageId, &str> = HashMap::new();
    for file in &downloads {
        *committed.entry(file.package_id).or_default() += file.committed_bytes.get();
        // A recovery volume that is gone is no reason by itself.
        if let Some(failure) = file.last_error.as_ref()
            && file.state == rd_core::DownloadState::Failed
            && !file.recovery
        {
            failures.entry(file.package_id).or_insert(&failure.message);
        }
    }
    let Ok(removed) = state.database.list_compat_history().await else {
        return error("history unavailable");
    };
    // Usenet only, in both halves: SABnzbd knows NZB jobs, and a torrent listed here too was
    // imported a second time by a client that shares its category with qBittorrent (RD-1490-13).
    let mut slots: Vec<serde_json::Value> = packages
        .iter()
        .filter(|package| in_history(package))
        .enumerate()
        .map(|(index, package)| {
            slot(
                index,
                package,
                map::category(package, &categories),
                committed.get(&package.id).copied().unwrap_or_default(),
                failures.get(&package.id).copied(),
            )
        })
        .collect();
    // The packages that left the queue, newest first after the ones still in it.
    let present: std::collections::HashSet<rd_core::PackageId> =
        packages.iter().map(|package| package.id).collect();
    // One that left without being unpacked has no files to import (RD-1650-25): it is gone, as a
    // job removed from SABnzbd's queue is.
    for entry in removed.iter().filter(|entry| {
        let not_unpacked =
            entry.outcome == rd_core::HistoryOutcome::Completed && entry.error_code.is_some();
        entry.kind == rd_core::DownloadKind::Usenet
            && !not_unpacked
            && !present.contains(&entry.package_id)
    }) {
        slots.push(entry_slot(slots.len(), entry));
    }
    let total: u64 = slots.iter().filter_map(|slot| slot["bytes"].as_u64()).sum();
    json(serde_json::json!({
        "history": {
            "noofslots": slots.len(),
            "ppslots": 0,
            "day_size": map::human_size(total),
            "week_size": map::human_size(total),
            "month_size": map::human_size(total),
            "total_size": map::human_size(total),
            "last_history_update": rd_core::Timestamp::now().unix_seconds(),
            "version": super::REPORTED_VERSION,
            "slots": slots,
        }
    }))
}

/// A Usenet package that reached an end state: a slot of this history.
fn in_history(package: &DownloadPackage) -> bool {
    map::is_usenet(package) && map::is_history(package)
}

fn slot(
    index: usize,
    package: &DownloadPackage,
    category: &str,
    bytes: u64,
    failure: Option<&str>,
) -> serde_json::Value {
    let failed = package.state == PackageState::Failed;
    // `storage` is the field an automation client reads to find the finished files; without
    // it an import silently does nothing. It is the package destination, which is where the
    // native pipeline promotes completed files to.
    serde_json::json!({
        "id": index,
        "nzo_id": map::nzo_id(package),
        "name": package.name,
        "nzb_name": format!("{}.nzb", package.name),
        "category": category,
        "pp": "D",
        "script": package.script.clone().unwrap_or_else(|| "None".to_owned()),
        "status": if failed { "Failed" } else { "Completed" },
        "fail_message": failure_message(package, failure),
        "storage": package.destination,
        "path": package.destination,
        "bytes": bytes,
        "size": map::human_size(bytes),
        "downloaded": bytes,
        "completeness": if failed { 0 } else { 100 },
        "download_time": 0,
        "postproc_time": 0,
        "stage_log": [],
        "url": "",
        "url_info": "",
        "report": "",
        "md5sum": "",
        "password": "",
        "action_line": "",
        "script_line": "",
        "series": "",
        "meta": serde_json::Value::Null,
        "loaded": false,
        "retry": 0,
    })
}

/// A history slot for a package that is no longer in the queue, from its history entry.
fn entry_slot(index: usize, entry: &rd_core::HistoryEntry) -> serde_json::Value {
    let failed = entry.outcome == rd_core::HistoryOutcome::Failed;
    let bytes = entry.total_bytes.get();
    // The stable code: the adapter has no catalogue to translate it with, and a client shows
    // it as it is.
    let fail_message = if failed {
        entry.error_code.clone().unwrap_or_default()
    } else {
        String::new()
    };
    serde_json::json!({
        "id": index,
        "nzo_id": map::nzo_id_of(entry.package_id),
        "name": entry.name,
        "nzb_name": format!("{}.nzb", entry.name),
        "category": entry.category.as_deref().unwrap_or("*"),
        "pp": "D",
        "script": "None",
        "status": if failed { "Failed" } else { "Completed" },
        "fail_message": fail_message,
        "storage": entry.destination,
        "path": entry.destination,
        "bytes": bytes,
        "size": map::human_size(bytes),
        "downloaded": bytes,
        "completeness": if failed { 0 } else { 100 },
        "download_time": 0,
        "postproc_time": 0,
        "completed": entry.finished_at.unix_seconds(),
        "stage_log": [],
        "url": "",
        "url_info": "",
        "report": "",
        "md5sum": "",
        "password": "",
        "action_line": "",
        "script_line": "",
        "series": "",
        "meta": serde_json::Value::Null,
        "loaded": false,
        "retry": 0,
    })
}

/// Why a package failed, in the one free-text field SABnzbd offers for it.
///
/// Left empty for anything that succeeded: a client shows this string to a user, and a
/// non-empty message on a completed import reads as a warning that is not there. `file` is what
/// the first of its files failed of, which says more than that the package did (RD-1400-06).
fn failure_message(package: &DownloadPackage, file: Option<&str>) -> String {
    if package.state != PackageState::Failed {
        return String::new();
    }
    if let Some(reason) = file {
        return rd_core::redact_text(reason);
    }
    match package.extraction_result {
        Some(rd_core::ExtractionResult::Failed) => "Unpacking failed".to_owned(),
        _ => "Post-processing failed".to_owned(),
    }
}

async fn delete(state: &AppState, query: &SabQuery) -> Response {
    let Some(value) = query.value.as_deref() else {
        return error("nzo_id not found");
    };
    let all = value.eq_ignore_ascii_case("all");
    let named: Vec<rd_core::PackageId> = if all {
        Vec::new()
    } else {
        value.split(',').filter_map(map::package_id).collect()
    };
    // Each named id is one read below: as many as a native bulk route takes (RD-1560-22).
    if !named.is_empty() && validate_bulk(named.len()).is_err() {
        return error("too many nzo_ids");
    }
    // Gone from this client's history, kept in the native one (RD-1100-04).
    if state
        .database
        .hide_history_from_compat((!all).then(|| named.clone()))
        .await
        .is_err()
    {
        return error("history unavailable");
    }
    let ids: Vec<rd_core::PackageId> = if all {
        match state.database.list_packages().await {
            Ok(packages) => packages
                .iter()
                .filter(|package| in_history(package))
                .map(|package| package.id)
                .collect(),
            Err(_) => return error("history unavailable"),
        }
    } else {
        // Only the ones still in the queue: a removed package has nothing left to remove. And
        // only Usenet ones: a torrent's id is no job of this client's (RD-1490-13).
        let mut kept = Vec::with_capacity(named.len());
        for id in named {
            match super::queue::usenet_job(state, id).await {
                Ok(true) => kept.push(id),
                Ok(false) => {}
                Err(_) => return error("history unavailable"),
            }
        }
        kept
    };
    if ids.is_empty() {
        return ok();
    }
    // `del_files=1` asks for the downloaded data to go as well. Removing the package rows
    // is the only thing this adapter does either way: the native removal already takes the
    // part files, and deleting finished files an automation client has just imported is a
    // destructive step that must stay a deliberate action in the application itself.
    // Forced: these clients name one item and expect it gone, and their protocols have no
    // way to carry back "it is still running, confirm first".
    match crate::package_handlers::remove_packages(state, ids, true).await {
        Ok(_) => ok(),
        Err(failure) => error(failure.message()),
    }
}
