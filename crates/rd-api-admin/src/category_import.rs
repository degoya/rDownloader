//! Categories taken over from SABnzbd or NZBGet (RD-1590-04).
//!
//! The same two steps as the Usenet servers (RD-1590-02), with the same file and the same limits:
//! the preview reads it and answers what each category would become here, the takeover reads it
//! again and creates the ones the person chose — or merges one into the category of the same name
//! here, setting only what the file sets. A category holds no secret; the servers' passwords in the
//! same file are never read by this path. Scripts are named, not taken over, and nothing is
//! written into SABnzbd or NZBGet. A folder that does not exist yet is made with the first package,
//! as for every category.

use axum::extract::State;
use rd_api_core::{
    extract::{Json, Path as AxumPath},
    foreign_config::{self, ForeignFormat},
    import_upload::{self, ImportFileBody},
};
use rd_core::{Category, CategoryId, StorageRootId};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

pub use crate::category_import_plan::{
    CategoryImportCandidate, CategoryImportExisting, CategoryImportStatus,
};
use crate::{
    ApiError, AppState, category_import_plan, config_handlers, dto::CreateCategoryRequest,
};

/// Colours a created category gets in turn; the person changes them in the category editor.
const COLORS: [&str; 8] = [
    "#38BDF8", "#A78BFA", "#F472B6", "#FB923C", "#FACC15", "#4ADE80", "#2DD4BF", "#94A3B8",
];

/// What the preview answers.
#[derive(Debug, Serialize, ToSchema)]
pub struct CategoryImportPreview {
    /// Which program's configuration the file is.
    pub format: ForeignFormat,
    /// Every category of the file, in file order.
    pub categories: Vec<CategoryImportCandidate>,
}

/// What to do with one chosen category.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CategoryImportAction {
    /// A new category; refused for a name that is taken (`category.name_taken`).
    #[default]
    Create,
    /// Into the category of the same name here (`existing`), or the default for SABnzbd's `*`:
    /// only what the file sets changes — the folder when it lies on a storage root here or is
    /// given, the post-processing and the default priority.
    Merge,
}

/// One chosen category, by the `key` the preview answered.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CategoryImportChoice {
    /// The candidate's `key` from the preview.
    pub key: String,
    /// Create a new category, or merge into the existing one of the same name.
    #[serde(default)]
    pub action: CategoryImportAction,
    /// Another storage root than the preview's; with `relative_path`, the person's own folder.
    #[serde(default)]
    pub storage_root_id: Option<StorageRootId>,
    /// The folder under the root, to override the suggestion.
    #[serde(default)]
    pub relative_path: Option<String>,
}

/// The takeover's choices, sent as JSON text in the `choices` field beside the file (or as the
/// JSON body's `choices`).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CategoryImportChoices {
    /// The categories to take over; any not named is left out.
    pub categories: Vec<CategoryImportChoice>,
}

/// One chosen category that was not taken over.
#[derive(Debug, Serialize, ToSchema)]
pub struct CategoryImportRefusal {
    /// The candidate's `key`.
    pub key: String,
    /// Why, a stable code.
    pub code: String,
}

/// What the takeover did.
#[derive(Debug, Default, Serialize, ToSchema)]
pub struct CategoryImportOutcome {
    /// The categories created.
    pub created: Vec<Category>,
    /// The existing categories the file was merged into.
    pub merged: Vec<Category>,
    /// The choices refused, with why.
    pub refused: Vec<CategoryImportRefusal>,
}

/// Preview the categories in a SABnzbd or NZBGet configuration.
///
/// The upload is `sabnzbd.ini`, a SABnzbd backup or `nzbget.conf`. Each category comes with its
/// folder placed on a storage root (or a suggestion), post-processing, priority and status;
/// nothing is stored, and the servers' passwords in the same file are never read.
#[utoipa::path(post, path = "/api/v1/category-import/preview", tag = "configuration", request_body(content((Vec<u8> = "multipart/form-data"), (import_upload::ImportFileUpload = "application/json"))), responses((status = 200, body = CategoryImportPreview), (status = 400, description = "The file is no SABnzbd or NZBGet configuration, not UTF-8, or a damaged or hostile archive (`import.*`)"), (status = 413, description = "The file is over 1 MiB (text) or 16 MiB (archive): `import.too_large`")))]
pub async fn preview_category_import(
    State(state): State<AppState>,
    body: ImportFileBody,
) -> Result<Json<CategoryImportPreview>, ApiError> {
    let file = import_upload::read_import_file(body).await?;
    let config = foreign_config::read(&file)?;
    drop(file);
    let existing = state.database.list_categories().await?;
    let roots = state.database.list_storage_roots().await?;
    Ok(Json(CategoryImportPreview {
        format: config.format(),
        categories: category_import_plan::candidates(&config.categories(), &existing, &roots),
    }))
}

/// Take over the chosen categories from a SABnzbd or NZBGet configuration.
///
/// The same file as for the preview, with a choice per category: create it, or merge it into the
/// existing one, optionally on another root and folder. The answer lists what was created, merged
/// and refused.
#[utoipa::path(post, path = "/api/v1/category-import", tag = "configuration", request_body(content((Vec<u8> = "multipart/form-data"), (import_upload::ImportFileUpload = "application/json"))), responses((status = 200, body = CategoryImportOutcome), (status = 400, description = "As the preview, or `choices` missing or not `{\"categories\": [...]}`: `import.choices_invalid`"), (status = 413, description = "`import.too_large`")))]
pub async fn import_categories(
    State(state): State<AppState>,
    body: ImportFileBody,
) -> Result<Json<CategoryImportOutcome>, ApiError> {
    let file = import_upload::read_import_file(body).await?;
    let choices: CategoryImportChoices = file
        .choices
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok())
        .ok_or_else(|| {
            ApiError::bad_request(
                "import.choices_invalid",
                "The takeover needs the chosen entries beside the file",
            )
        })?;
    let config = foreign_config::read(&file)?;
    drop(file);
    let existing = state.database.list_categories().await?;
    let roots = state.database.list_storage_roots().await?;
    let plans = category_import_plan::candidates(&config.categories(), &existing, &roots);
    let mut outcome = CategoryImportOutcome::default();
    let mut seen: Vec<&str> = Vec::new();
    for (index, choice) in choices.categories.iter().enumerate() {
        let Some(plan) = plans.iter().find(|plan| plan.key == choice.key) else {
            outcome.refuse(&choice.key, "category_import.category_unknown");
            continue;
        };
        // A key chosen twice is taken over once.
        if seen.contains(&plan.key.as_str()) {
            continue;
        }
        seen.push(&plan.key);
        if let Some(code) = blocked(plan, choice.action) {
            outcome.refuse(&plan.key, &code);
            continue;
        }
        let result = match choice.action {
            CategoryImportAction::Create => create(&state, plan, choice, index).await,
            CategoryImportAction::Merge => merge(&state, plan, choice, &existing).await,
        };
        match result {
            Ok(category) if choice.action == CategoryImportAction::Create => {
                outcome.created.push(category);
            }
            Ok(category) => outcome.merged.push(category),
            Err(error) => outcome.refuse(&plan.key, error.code()),
        }
    }
    Ok(Json(outcome))
}

impl CategoryImportOutcome {
    fn refuse(&mut self, key: &str, code: &str) {
        self.refused.push(CategoryImportRefusal {
            key: key.to_owned(),
            code: code.to_owned(),
        });
    }
}

/// Why a category cannot go the way chosen, before anything is written.
fn blocked(plan: &CategoryImportCandidate, action: CategoryImportAction) -> Option<String> {
    let code = match (plan.status, action) {
        (CategoryImportStatus::Refused, _) => {
            return Some(
                plan.reason
                    .clone()
                    .unwrap_or_else(|| "category_import.refused".to_owned()),
            );
        }
        (CategoryImportStatus::DefaultSuggestion, CategoryImportAction::Create) => {
            "category_import.default_not_created"
        }
        (CategoryImportStatus::Conflict, CategoryImportAction::Create) => "category.name_taken",
        (
            CategoryImportStatus::Ready | CategoryImportStatus::Outside,
            CategoryImportAction::Merge,
        ) => "category_import.nothing_to_merge",
        _ => return None,
    };
    Some(code.to_owned())
}

/// The folder chosen for the category: the person's, else the preview's.
fn folder(
    plan: &CategoryImportCandidate,
    choice: &CategoryImportChoice,
) -> Option<(StorageRootId, String)> {
    match (choice.storage_root_id, &choice.relative_path) {
        (Some(root), Some(relative)) => Some((root, relative.trim().to_owned())),
        (Some(root), None) => Some((root, plan.relative_path.clone())),
        (None, Some(relative)) => plan
            .storage_root_id
            .map(|root| (root, relative.trim().to_owned())),
        (None, None) => plan
            .storage_root_id
            .map(|root| (root, plan.relative_path.clone())),
    }
}

async fn create(
    state: &AppState,
    plan: &CategoryImportCandidate,
    choice: &CategoryImportChoice,
    index: usize,
) -> Result<Category, ApiError> {
    let (storage_root_id, relative_path) = folder(plan, choice).ok_or_else(|| {
        ApiError::bad_request(
            category_import_plan::REFUSAL_NO_STORAGE_ROOT,
            "There is no storage root for the category",
        )
    })?;
    let request = CreateCategoryRequest {
        name: plan.name.clone(),
        color: COLORS[index % COLORS.len()].to_owned(),
        storage_root_id,
        relative_path,
        is_default: false,
        selectable: true,
        postprocess_level: plan.postprocess_level,
        script: None,
        cleanup_extensions: None,
        recursive_unpack: None,
        unpack_to_subfolder: None,
        direct_unpack: None,
        malware_scan: None,
        sfv_verify: None,
        safe_postproc: None,
        delete_par2: None,
        upload_enabled: None,
        upload_remote: None,
        unwrap_package_folder: None,
    };
    let (_, Json(created)) =
        config_handlers::create_category(State(state.clone()), Json(request)).await?;
    with_priority(state, created, plan).await
}

async fn merge(
    state: &AppState,
    plan: &CategoryImportCandidate,
    choice: &CategoryImportChoice,
    existing: &[Category],
) -> Result<Category, ApiError> {
    let target = plan
        .existing
        .as_ref()
        .and_then(|known| existing.iter().find(|category| category.id == known.id))
        .ok_or_else(|| ApiError::not_found("category.not_found", "Category not found"))?;
    // The folder only when the file's lies on a root here or the person gave one: a suggestion
    // made up from the name is no reason to move an existing category.
    let given = choice.storage_root_id.is_some() || choice.relative_path.is_some();
    let (storage_root_id, relative_path) = if given || plan.on_storage_root {
        folder(plan, choice)
            .unwrap_or_else(|| (target.storage_root_id, target.relative_path.clone()))
    } else {
        (target.storage_root_id, target.relative_path.clone())
    };
    let request = CreateCategoryRequest {
        name: target.name.clone(),
        color: target.color.clone(),
        storage_root_id,
        relative_path,
        is_default: target.is_default,
        selectable: target.selectable,
        postprocess_level: plan.postprocess_level.or(target.postprocess_level),
        script: target.script.clone(),
        cleanup_extensions: target.cleanup_extensions.clone(),
        recursive_unpack: target.recursive_unpack,
        unpack_to_subfolder: target.unpack_to_subfolder,
        direct_unpack: target.direct_unpack,
        malware_scan: target.malware_scan,
        sfv_verify: target.sfv_verify,
        safe_postproc: target.safe_postproc,
        delete_par2: target.delete_par2,
        upload_enabled: target.upload_enabled,
        upload_remote: target.upload_remote.clone(),
        unwrap_package_folder: target.unwrap_package_folder,
    };
    let Json(merged) =
        config_handlers::update_category(State(state.clone()), AxumPath(target.id), Json(request))
            .await?;
    with_priority(state, merged, plan).await
}

/// Sets the file's priority, when it has one, and answers the category as stored.
async fn with_priority(
    state: &AppState,
    category: Category,
    plan: &CategoryImportCandidate,
) -> Result<Category, ApiError> {
    let Some(priority) = plan.default_priority else {
        return reread(state, category.id).await;
    };
    state
        .database
        .set_category_default_priority(category.id, Some(priority))
        .await?;
    reread(state, category.id).await
}

/// The category as the store has it, every column included.
async fn reread(state: &AppState, id: CategoryId) -> Result<Category, ApiError> {
    state
        .database
        .list_categories()
        .await?
        .into_iter()
        .find(|category| category.id == id)
        .ok_or_else(|| ApiError::not_found("category.not_found", "Category not found"))
}
