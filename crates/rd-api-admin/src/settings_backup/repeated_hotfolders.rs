//! Hot folders of a bundle that watch a folder another one of it watches already (RD-1720-03).
//! Creating one refuses that; a bundle from before the check may hold a pair, and is never
//! refused for it: the first entry stays, every later one is left out and named.
//!
//! Nothing in the configuration refers to a hot folder, so leaving one out leaves nothing
//! dangling.

use super::*;

/// A hot folder of the bundle an import does not take, because an earlier one of the bundle
/// watches the same folder.
#[derive(Clone, Debug, serde::Serialize, utoipa::ToSchema)]
pub struct LeftOutHotfolder {
    /// The hotfolder's name in the bundle.
    pub name: String,
    /// As the bundle spells it.
    pub path: String,
}

/// Takes the later entries of a place out of `bundle` and answers them in the bundle's order.
/// Only this machine's folders are compared, as on create: the path of a capture agent's folder
/// says nothing here.
pub(super) async fn leave_out_repeated_hotfolders(
    bundle: &mut SettingsBundle,
) -> Result<Vec<LeftOutHotfolder>, ApiError> {
    let places = crate::config_handlers::places_of(bundle.hotfolders.clone()).await?;
    let mut watched = HashSet::new();
    let repeated: HashSet<rd_core::HotFolderId> = places
        .into_iter()
        .filter_map(|(id, place)| (!watched.insert(place)).then_some(id))
        .collect();
    let (left_out, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut bundle.hotfolders)
        .into_iter()
        .partition(|hotfolder| repeated.contains(&hotfolder.id));
    bundle.hotfolders = kept;
    Ok(left_out
        .into_iter()
        .map(|hotfolder| LeftOutHotfolder {
            name: hotfolder.name,
            path: hotfolder.path,
        })
        .collect())
}
