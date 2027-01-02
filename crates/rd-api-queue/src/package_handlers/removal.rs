//! Removing packages from the queue, with their files or without them.

use super::*;
use rd_core::DownloadState;

use crate::download_handlers::Discard;

/// `?force=true` on a package removal: cancel whatever is still running and remove it anyway.
/// `?delete_files=true`: every file of the package goes from disk too, finished and seeding
/// ones included (RD-1530-02); without it finished files stay in the destination folder.
#[derive(serde::Deserialize, utoipa::IntoParams)]
pub struct PackageDeleteParams {
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub delete_files: bool,
}

#[utoipa::path(delete, path = "/api/v1/packages/{id}", tag = "downloads", params(("id" = rd_core::PackageId, Path), PackageDeleteParams), responses((status = 200, body = MessageResponse), (status = 404), (status = 409)))]
pub async fn delete_package(
    State(state): State<AppState>,
    audit: crate::audit::AuditContext,
    Path(id): Path<PackageId>,
    Query(params): Query<PackageDeleteParams>,
) -> Result<Json<MessageResponse>, ApiError> {
    let removal = remove_packages_reporting(
        &state,
        vec![id],
        params.force,
        files_discard(params.delete_files),
    )
    .await?;
    if removal.packages.is_empty() {
        return Err(crate::error_codes::package_not_found());
    }
    for (id, complete) in &removal.packages {
        crate::audit::record(
            &state,
            removal_event(*complete)
                .by(&audit)
                .target("package", id)
                .detail("forced", params.force)
                .detail("delete_files", params.delete_files),
        )
        .await;
    }
    if let Some(error) = removal.error {
        return Err(error);
    }
    Ok(Json(MessageResponse::new(
        "package.removed",
        "Package removed from the download list",
    )))
}

#[utoipa::path(post, path = "/api/v1/packages/delete", tag = "downloads", request_body = PackageDeleteRequest, responses((status = 200, body = MessageResponse), (status = 409)))]
pub async fn delete_packages(
    State(state): State<AppState>,
    audit: crate::audit::AuditContext,
    Json(request): Json<PackageDeleteRequest>,
) -> Result<Json<MessageResponse>, ApiError> {
    validate_bulk(request.ids.len())?;
    let removal = remove_packages_reporting(
        &state,
        request.ids,
        request.force,
        files_discard(request.delete_files),
    )
    .await?;
    // One record per package rather than one per request: an audit log whose rows mean
    // "somebody deleted between one and two hundred things" cannot answer whether a
    // particular package was deleted, which is the only question anybody asks of it. Written
    // for every package that went, also when a later one failed (RD-1540-05).
    for (id, complete) in &removal.packages {
        crate::audit::record(
            &state,
            removal_event(*complete)
                .by(&audit)
                .target("package", id)
                .detail("forced", request.force)
                .detail("delete_files", request.delete_files)
                .detail("bulk", true),
        )
        .await;
    }
    if let Some(error) = removal.error {
        return Err(error);
    }
    let removed = removal.packages.len();
    Ok(Json(
        MessageResponse::new(
            "package.bulk_removed",
            format!("{removed} package(s) removed from the download list"),
        )
        .with_count(removed),
    ))
}

/// Removes every file (and incomplete part file) of the packages; the package rows disappear
/// with their last file. Returns the number of packages found.
///
/// `force` decides what happens to a package that is still working. Without it the request is
/// refused, because removing such a package cancels its running files and deletes what they had
/// already written — the silent version of that cost a user the half-downloaded part of a
/// package he only meant to tidy up (RD-107-07). With it the caller has said so explicitly.
pub async fn remove_packages(
    state: &AppState,
    ids: Vec<PackageId>,
    force: bool,
) -> Result<usize, ApiError> {
    remove_packages_discarding(state, ids, force, Discard::Nothing).await
}

/// [`remove_packages`], and with `delete_files` every file of the packages goes from disk as
/// well, finished and seeding ones included (RD-1530-02): what the delete dialogs' checkbox,
/// the REST switch and the MCP tool's parameter ask for. A file that never finished takes only
/// what it wrote, and only a package's own files below its folder go (RD-1540-05). Extracted
/// contents are not files of the package and stay.
pub async fn remove_packages_with_files(
    state: &AppState,
    ids: Vec<PackageId>,
    force: bool,
    delete_files: bool,
) -> Result<usize, ApiError> {
    remove_packages_discarding(state, ids, force, files_discard(delete_files)).await
}

/// [`remove_packages`] for a client that asked for the data too but keeps what finished
/// (RD-1400-06): an unfinished torrent takes its files along. They are written under their final
/// names and at full size, so what stayed behind looked like a finished download.
pub async fn remove_packages_and_unfinished_data(
    state: &AppState,
    ids: Vec<PackageId>,
) -> Result<usize, ApiError> {
    remove_packages_discarding(state, ids, true, Discard::Unfinished).await
}

/// Removes one package whose finished torrent the application that handed it over wants gone, its
/// files with it (RD-1780-01), and writes the audit record.
///
/// Not forced: a package that still seeds or is being post-processed is refused and nothing of it
/// goes. The caller has asked whether the torrent came from such an application at all.
pub async fn remove_handed_over_package(
    state: &AppState,
    audit: &crate::audit::AuditContext,
    id: PackageId,
) -> Result<(), ApiError> {
    let removal = remove_packages_reporting(state, vec![id], false, Discard::HandedOver).await?;
    for (id, complete) in &removal.packages {
        crate::audit::record(
            state,
            removal_event(*complete)
                .by(audit)
                .target("package", id)
                .detail("forced", false)
                .detail("delete_files", true)
                .detail("client", "qbittorrent"),
        )
        .await;
    }
    removal.error.map_or(Ok(()), Err)
}

/// What `delete_files` asks of each file.
fn files_discard(delete_files: bool) -> Discard {
    if delete_files {
        Discard::All
    } else {
        Discard::Nothing
    }
}

/// The audit record of one package that went: a failure when one of its files stayed.
pub(crate) fn removal_event(complete: bool) -> crate::audit::AuditEvent {
    let action = rd_core::AuditAction::PackageDeleted;
    if complete {
        crate::audit::AuditEvent::success(action)
    } else {
        crate::audit::AuditEvent::failure(action).detail("files_remove_failed", true)
    }
}

/// What a package removal did, for the audit: every package whose removal began, in the order
/// asked, with whether all of its files went, and the error that a file left behind.
pub(crate) struct PackageRemoval {
    pub(crate) packages: Vec<(PackageId, bool)>,
    pub(crate) error: Option<ApiError>,
}

/// [`remove_packages`], and the files take their data with them as `discard` says: with
/// `Unfinished` every file that had not finished takes what it wrote outside staging
/// (RD-180-21), finished and seeding files keep theirs; with `All` every finished file goes from
/// disk, and one that never finished takes only what it wrote (RD-1540-05).
pub(crate) async fn remove_packages_discarding(
    state: &AppState,
    ids: Vec<PackageId>,
    force: bool,
    discard: Discard,
) -> Result<usize, ApiError> {
    let removal = remove_packages_reporting(state, ids, force, discard).await?;
    match removal.error {
        Some(error) => Err(error),
        None => Ok(removal.packages.len()),
    }
}

/// [`remove_packages_discarding`], answering what went even when a file stayed behind. An `Err`
/// means nothing was removed: every package is asked whether it is busy before the first one
/// goes, since a busy package in the middle of the list refused the request after the ones
/// before it had gone, files and all, without an audit record (RD-1540-05).
pub(crate) async fn remove_packages_reporting(
    state: &AppState,
    ids: Vec<PackageId>,
    force: bool,
    discard: Discard,
) -> Result<PackageRemoval, ApiError> {
    let packages = state.database.list_packages().await?;
    let downloads = state.database.list_downloads().await?;
    // Only read when it can change the answer: an unconditional removal does not care.
    let pending = if force {
        HashSet::new()
    } else {
        state.queue.extraction.pending().await
    };
    let mut targets = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(package) = packages.iter().find(|package| package.id == id)
            && !targets
                .iter()
                .any(|target: &&rd_core::DownloadPackage| target.id == id)
        {
            targets.push(package);
        }
    }
    if !force {
        for package in &targets {
            if let Some(code) = blocking_code(package, &downloads, &pending) {
                return Err(busy_error(code, &package.name));
            }
        }
    }
    let mut removed = Vec::with_capacity(targets.len());
    let mut errors = Vec::new();
    for package in targets {
        let files: Vec<_> = downloads
            .iter()
            .filter(|file| file.package_id == package.id)
            .collect();
        let asked: Vec<_> = files
            .iter()
            .map(|file| (file.id, discard_of(file.state, discard)))
            .collect();
        // Together, so the package is judged once and not after every file (RD-1640-07).
        let answers = crate::download_handlers::remove_files(state, &asked).await;
        let mut complete = true;
        for (file, answer) in files.into_iter().zip(answers) {
            if let Err(error) = answer {
                complete = false;
                errors.push(format!("{}: {error}", file.file_name));
            }
        }
        removed.push((package.id, complete));
    }
    let error = errors.first().map(|first| {
        let count = errors.len();
        ApiError::conflict(
            "package.files_remove_failed",
            format!("{count} file(s) could not be removed: {first}"),
        )
        .with_param("count", count)
        .with_param("detail", first)
    });
    Ok(PackageRemoval {
        packages: removed,
        error,
    })
}

/// What a file in `state` gives up when its package goes with `discard`. A file that never
/// finished has no payload of its own: the name it carries may be a stranger's file the
/// collision rule kept (RD-1540-05).
const fn discard_of(state: DownloadState, discard: Discard) -> Discard {
    let finished = matches!(state, DownloadState::Completed | DownloadState::Seeding);
    match discard {
        Discard::Unfinished if finished => Discard::Nothing,
        Discard::All if !finished => Discard::Unfinished,
        other => other,
    }
}
