//! What each category of a SABnzbd or NZBGet file would become here (RD-1590-04): its folder on a
//! storage root, its conflict with a category of the same name, its hints. No I/O; the handlers
//! in `category_import` read the file and the store and write.

use std::path::{Component, Path};

use rd_api_core::foreign_config::ForeignCategory;
use rd_core::{
    Category, CategoryId, DownloadPriority, PostprocessLevel, StorageRootConfig, StorageRootId,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// The folder is on no storage root here; the suggestion is the default root and the name.
pub(crate) const HINT_FOLDER_OUTSIDE: &str = "category_import.folder_outside";
/// Another category points at the same folder; allowed.
pub(crate) const HINT_FOLDER_SHARED: &str = "category_import.folder_shared";
/// There is no storage root here to put the category on.
pub(crate) const REFUSAL_NO_STORAGE_ROOT: &str = "category_import.no_storage_root";

/// What the takeover would do with one category.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CategoryImportStatus {
    /// Can be created; its folder is on a storage root here.
    Ready,
    /// Can be created; its folder is on no storage root here, so the folder is a suggestion.
    Outside,
    /// A category of the same name is here (`existing`); skipped unless merged into it.
    Conflict,
    /// SABnzbd's `*`: never created, offered for merging into the default category here.
    DefaultSuggestion,
    /// Cannot be taken over; `reason` says why.
    Refused,
}

/// The category here an imported one meets: of the same name, or the default for `*`.
#[derive(Debug, Serialize, ToSchema)]
pub struct CategoryImportExisting {
    /// The existing category.
    pub id: CategoryId,
    /// Its name.
    pub name: String,
    /// Its storage root.
    pub storage_root_id: StorageRootId,
    /// Its folder under the root.
    pub relative_path: String,
    /// Its post-processing.
    pub postprocess_level: Option<PostprocessLevel>,
    /// Its default priority.
    pub default_priority: Option<DownloadPriority>,
}

/// One category of the file as it would be created here.
#[derive(Debug, Serialize, ToSchema)]
pub struct CategoryImportCandidate {
    /// Names the category in the takeover's choices: SABnzbd's section name, NZBGet's
    /// `CategoryN`.
    pub key: String,
    /// The name it gets here.
    pub name: String,
    /// The folder as the file has it, worked out to an absolute path; `null` when it could not be.
    pub source_folder: Option<String>,
    /// Where it lands here: the root the folder lies on, or the suggestion (the default root).
    pub storage_root_id: Option<StorageRootId>,
    /// Relative to `storage_root_id`; for a folder on no root, the category's name.
    pub relative_path: String,
    /// Whether `source_folder` lies on a storage root here; otherwise the folder is a
    /// suggestion the person may change.
    pub on_storage_root: bool,
    /// The post-processing taken from the file; `null` when it sets none.
    pub postprocess_level: Option<PostprocessLevel>,
    /// The priority taken from the file; `null` when it sets none.
    pub default_priority: Option<DownloadPriority>,
    /// The script the category runs there: named only, never taken over.
    pub script: Option<String>,
    /// What the takeover would do with it.
    pub status: CategoryImportStatus,
    /// Why it is refused, a stable code.
    pub reason: Option<String>,
    /// Stable codes under `category_import.`.
    pub hints: Vec<String>,
    /// The file's settings that have nothing to map onto here, by their names in the file.
    pub ignored: Vec<String>,
    /// Whether the interface ticks it at first: `ready` and `outside`; a conflict is skipped.
    pub selected: bool,
    /// The category here with the same name, when there is one.
    pub existing: Option<CategoryImportExisting>,
}

/// Maps the file's categories onto what would be created here.
#[must_use]
pub(crate) fn candidates(
    categories: &[ForeignCategory],
    existing: &[Category],
    roots: &[StorageRootConfig],
) -> Vec<CategoryImportCandidate> {
    let default_root = roots
        .iter()
        .find(|root| root.is_default)
        .or_else(|| roots.first());
    let mut planned: Vec<CategoryImportCandidate> = categories
        .iter()
        .map(|category| candidate(category, existing, roots, default_root))
        .collect();
    // Two categories on one folder are allowed, with a hint: the file's among each other and
    // against the categories here, the one it would merge into left out.
    let places: Vec<Option<(StorageRootId, String)>> = planned.iter().map(place).collect();
    for (index, plan) in planned.iter_mut().enumerate() {
        let Some(own) = &places[index] else {
            continue;
        };
        let merges_into = plan.existing.as_ref().map(|known| known.id);
        let here = existing.iter().any(|known| {
            Some(known.id) != merges_into
                && (known.storage_root_id, folder_key(&known.relative_path)) == *own
        });
        let in_file = places
            .iter()
            .enumerate()
            .any(|(other, place)| other != index && place.as_ref() == Some(own));
        if here || in_file {
            plan.hints.push(HINT_FOLDER_SHARED.to_owned());
        }
    }
    planned
}

fn candidate(
    category: &ForeignCategory,
    existing: &[Category],
    roots: &[StorageRootConfig],
    default_root: Option<&StorageRootConfig>,
) -> CategoryImportCandidate {
    let mut hints: Vec<String> = category
        .hints
        .iter()
        .map(|hint| (*hint).to_owned())
        .collect();
    let name = category.name.trim().to_owned();
    let placed = category
        .folder
        .as_deref()
        .and_then(|folder| on_root(folder, roots));
    let (storage_root_id, relative_path, inside) = match placed {
        Some((root, relative)) => (Some(root), relative, true),
        None => (
            default_root.map(|root| root.id),
            rd_files::sanitize_file_name(&name),
            false,
        ),
    };
    if !inside && category.folder.is_some() {
        hints.push(HINT_FOLDER_OUTSIDE.to_owned());
    }
    let meets = if category.is_default {
        existing.iter().find(|known| known.is_default)
    } else {
        existing
            .iter()
            .find(|known| known.name.to_lowercase() == name.to_lowercase())
    };
    let reason = category.refusal.map(str::to_owned).or_else(|| {
        storage_root_id
            .is_none()
            .then(|| REFUSAL_NO_STORAGE_ROOT.to_owned())
    });
    let status = if reason.is_some() {
        CategoryImportStatus::Refused
    } else if category.is_default {
        CategoryImportStatus::DefaultSuggestion
    } else if meets.is_some() {
        CategoryImportStatus::Conflict
    } else if inside {
        CategoryImportStatus::Ready
    } else {
        CategoryImportStatus::Outside
    };
    CategoryImportCandidate {
        key: category.key.clone(),
        name,
        source_folder: category.folder.clone(),
        storage_root_id,
        relative_path,
        on_storage_root: inside,
        postprocess_level: category.postprocess_level,
        default_priority: category.default_priority,
        script: category.script.clone(),
        status,
        reason,
        hints,
        ignored: category
            .ignored
            .iter()
            .map(|field| (*field).to_owned())
            .collect(),
        selected: matches!(
            status,
            CategoryImportStatus::Ready | CategoryImportStatus::Outside
        ),
        existing: meets.map(|known| CategoryImportExisting {
            id: known.id,
            name: known.name.clone(),
            storage_root_id: known.storage_root_id,
            relative_path: known.relative_path.clone(),
            postprocess_level: known.postprocess_level,
            default_priority: known.default_priority,
        }),
    }
}

/// The storage root `folder` lies on, the deepest when roots nest, and the path below it with
/// `/` between the parts.
pub(crate) fn on_root(
    folder: &str,
    roots: &[StorageRootConfig],
) -> Option<(StorageRootId, String)> {
    roots
        .iter()
        .filter_map(|root| {
            let below = Path::new(folder).strip_prefix(Path::new(&root.path)).ok()?;
            let parts: Option<Vec<&str>> = below
                .components()
                .map(|part| match part {
                    Component::Normal(part) => part.to_str(),
                    _ => None,
                })
                .collect();
            Some((root.path.len(), root.id, parts?.join("/")))
        })
        .max_by_key(|(depth, _, _)| *depth)
        .map(|(_, id, relative)| (id, relative))
}

/// Where a category that can be taken over would land; `None` for one that cannot.
fn place(plan: &CategoryImportCandidate) -> Option<(StorageRootId, String)> {
    (plan.status != CategoryImportStatus::Refused)
        .then_some(plan.storage_root_id)
        .flatten()
        .map(|root| (root, folder_key(&plan.relative_path)))
}

/// A folder compared without case and without a trailing separator.
fn folder_key(relative: &str) -> String {
    relative.trim_matches('/').to_lowercase()
}

#[cfg(test)]
#[path = "category_import_plan_tests.rs"]
mod tests;
