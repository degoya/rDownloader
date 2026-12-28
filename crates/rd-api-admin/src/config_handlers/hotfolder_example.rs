//! A path a new watched folder can have on this installation (#65).
//!
//! The form used to suggest `/config/watch`, which lies inside the data directory of the Docker
//! image and was refused. The one place known to work is beside the downloads: a storage root is a
//! folder the service can write to, and in a container one that is mounted.

use std::path::{Path, PathBuf};

use rd_files::{PathPersistence, PersistenceProbe, ProtectedDirectory, resolved_place};

use super::*;

/// The folder's name below a storage root; further ones get a number.
const NAME: &str = "watch";
const MOST: usize = 50;

#[derive(serde::Serialize, utoipa::ToSchema)]
pub struct HotFolderExample {
    /// The full path of a folder the service can watch; it need not exist yet. `null` when no
    /// storage root and no download folder is there to put one in.
    pub path: Option<String>,
}

/// A path that works for a new watched folder on this installation: `watch` in the default storage
/// root, or in the first place that has room for it. Outside the service's own folders, not yet
/// watched, and in a container preferably on a mount that outlives it.
#[utoipa::path(get, path = "/api/v1/hotfolders/example", tag = "configuration", responses((status = 200, body = HotFolderExample)))]
pub async fn hotfolder_example(
    State(state): State<AppState>,
) -> Result<Json<HotFolderExample>, ApiError> {
    let protected = protected_directories(&state, None).await;
    let path = working_example(&state, &protected).await?;
    Ok(Json(HotFolderExample {
        path: path.map(|path| path.to_string_lossy().into_owned()),
    }))
}

pub(crate) async fn working_example(
    state: &AppState,
    protected: &[ProtectedDirectory],
) -> Result<Option<PathBuf>, ApiError> {
    let mut roots = state.database.list_storage_roots().await?;
    roots.sort_by_key(|root| !root.is_default);
    let watched: Vec<PathBuf> = watched_places(state)
        .await?
        .into_iter()
        .map(|(_, place)| place)
        .collect();
    let probe = PersistenceProbe::detect();
    let mut bases: Vec<PathBuf> = roots
        .iter()
        .map(|root| Path::new(&root.path))
        .chain([state.scheduler.downloads_directory()])
        // Resolved where it is relative: a watched folder needs its full path.
        .filter_map(|base| std::path::absolute(base).ok())
        .filter(|base| base.is_dir())
        .collect();
    // A place that does not outlive the container is only the last resort.
    bases.sort_by_key(|base| probe.classify(base) == PathPersistence::Ephemeral);
    Ok(bases
        .iter()
        .find_map(|base| free_folder(base, &watched, protected)))
}

/// Where every folder watched on this machine is, whichever way its path is spelled: through a link,
/// in other case or by a short name on Windows.
pub(super) async fn watched_places(
    state: &AppState,
) -> Result<Vec<(rd_core::HotFolderId, PathBuf)>, ApiError> {
    places_of(state.database.list_hotfolders().await?).await
}

/// The places of those of `folders` this machine watches, in their order: what two entries are
/// compared by. A capture agent's folder is none of this machine's paths.
pub(crate) async fn places_of(
    folders: Vec<rd_core::HotFolderConfig>,
) -> Result<Vec<(rd_core::HotFolderId, PathBuf)>, ApiError> {
    // A watched folder may lie on a share that answers slowly.
    tokio::task::spawn_blocking(move || {
        folders
            .into_iter()
            .filter(|folder| matches!(folder.executor, rd_core::HotFolderExecutor::Daemon))
            .map(|folder| (folder.id, resolved_place(Path::new(&folder.path))))
            .collect()
    })
    .await
    .map_err(|error| ApiError::from(anyhow::Error::from(error)))
}

/// `base/watch`, or the first numbered one nobody watches and no protected directory touches.
fn free_folder(
    base: &Path,
    watched: &[PathBuf],
    protected: &[ProtectedDirectory],
) -> Option<PathBuf> {
    (1..=MOST)
        .map(|number| match number {
            1 => base.join(NAME),
            _ => base.join(format!("{NAME}-{number}")),
        })
        .find(|path| {
            !watched.contains(&resolved_place(path))
                && rd_files::protected_collision(path, protected).is_none()
        })
}
