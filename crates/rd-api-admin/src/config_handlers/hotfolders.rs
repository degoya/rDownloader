//! Hot folders: list, create, change and delete.

use super::*;

/// A watched folder's name is unique, and so is its folder; a second one is a `409`.
const TAKEN: &str = "hotfolder.name_or_path_taken";
const TAKEN_MESSAGE: &str = "A watched folder with this name or folder already exists";

#[utoipa::path(get, path = "/api/v1/hotfolders", tag = "configuration", responses((status = 200, body = [rd_core::HotFolderConfig])))]
pub async fn list_hotfolders(
    State(state): State<AppState>,
) -> Result<Json<Vec<rd_core::HotFolderConfig>>, ApiError> {
    Ok(Json(state.database.list_hotfolders().await?))
}

pub(super) async fn validated_hotfolder(
    state: &AppState,
    request: CreateHotFolderRequest,
    changed: Option<rd_core::HotFolderId>,
) -> Result<rd_db::NewHotFolder, ApiError> {
    validate_name(&request.name)?;
    for subfolder in [&request.processed_path, &request.failed_path] {
        required_text(
            subfolder,
            TextLimit::Unbounded,
            "hotfolder.subfolders_required",
            "Processed and failed paths must not be empty",
        )?;
    }
    validate_relative(
        &request.processed_path,
        "hotfolder.processed_path_invalid",
        "Processed path",
    )?;
    validate_relative(
        &request.failed_path,
        "hotfolder.failed_path_invalid",
        "Failed path",
    )?;
    required_text(
        &request.path,
        TextLimit::Unbounded,
        "hotfolder.path_required",
        "Hotfolder path is required",
    )?;
    if matches!(request.executor, rd_core::HotFolderExecutor::Daemon) {
        let path = PathBuf::from(&request.path);
        if !path.is_absolute() {
            return Err(ApiError::bad_request(
                "hotfolder.path_not_absolute",
                "Daemon hotfolder path must be absolute",
            ));
        }
        // Before the folder is created: a refused path must not be left behind as a directory.
        let protected = protected_directories(state, None).await;
        let example = working_example(state, &protected).await?;
        refuse_protected_hotfolder(&path, &protected, example.as_deref())?;
        refuse_watched(state, &path, changed).await?;
        if let Err(error) = tokio::fs::create_dir_all(&path).await {
            return Err(not_creatable(&path, &error, example.as_deref()));
        }
    }
    if let Some(category_id) = request.category_id
        && !state
            .database
            .list_categories()
            .await?
            .iter()
            .any(|category| category.id == category_id)
    {
        return Err(ApiError::bad_request(
            "category.not_found",
            "Category not found",
        ));
    }
    Ok(rd_db::NewHotFolder {
        name: request.name.trim().to_owned(),
        executor: request.executor,
        path: request.path,
        recursive: request.recursive,
        category_id: request.category_id,
        import_mode: request.import_mode,
        start_containers: request.start_containers,
        processed_path: request.processed_path,
        failed_path: request.failed_path,
        enabled: request.enabled,
    })
}

/// Refuses a folder another entry watches already, however either path is spelled: two watchers
/// would both take the same file. The store compares the text alone. `changed` is the entry being
/// changed; one that stays where it is passes, so a pair from before this check can still be edited.
async fn refuse_watched(
    state: &AppState,
    path: &std::path::Path,
    changed: Option<rd_core::HotFolderId>,
) -> Result<(), ApiError> {
    let place = rd_files::resolved_place(path);
    let watched = watched_places(state).await?;
    let stays = watched
        .iter()
        .any(|(id, at)| Some(*id) == changed && *at == place);
    if !stays && watched.iter().any(|(_, at)| *at == place) {
        return Err(ApiError::conflict(TAKEN, TAKEN_MESSAGE));
    }
    Ok(())
}

/// A folder that is not there and cannot be made: in a container a path nobody mounted, which used
/// to answer as an internal error (#65).
fn not_creatable(
    path: &std::path::Path,
    error: &std::io::Error,
    example: Option<&std::path::Path>,
) -> ApiError {
    tracing::warn!(%error, path = %path.display(), "a watched folder could not be created");
    let refusal = format!("The folder {} cannot be created: {error}", path.display());
    let refused = match example {
        Some(example) => ApiError::bad_request(
            "hotfolder.path_not_creatable",
            format!("{refusal}. This one works: {}", example.display()),
        )
        .with_param("example", example.display()),
        None => ApiError::bad_request("hotfolder.path_not_creatable", refusal),
    };
    refused
        .with_param("path", path.display())
        .with_param("detail", error)
}

#[utoipa::path(post, path = "/api/v1/hotfolders", tag = "configuration", request_body = CreateHotFolderRequest, responses((status = 201, body = rd_core::HotFolderConfig), (status = 409)))]
pub async fn create_hotfolder(
    State(state): State<AppState>,
    Json(request): Json<CreateHotFolderRequest>,
) -> Result<(StatusCode, Json<rd_core::HotFolderConfig>), ApiError> {
    let input = validated_hotfolder(&state, request, None).await?;
    let value = state
        .database
        .create_hotfolder(input)
        .await
        .map_err(|error| store_duplicate(error, TAKEN, TAKEN_MESSAGE))?;
    state.intake.hotfolders.start(value.clone()).await?;
    Ok((StatusCode::CREATED, Json(value)))
}

#[utoipa::path(put, path = "/api/v1/hotfolders/{id}", tag = "configuration", params(("id" = rd_core::HotFolderId, Path)), request_body = CreateHotFolderRequest, responses((status = 200, body = rd_core::HotFolderConfig), (status = 404), (status = 409)))]
pub async fn update_hotfolder(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<rd_core::HotFolderId>,
    Json(request): Json<CreateHotFolderRequest>,
) -> Result<Json<rd_core::HotFolderConfig>, ApiError> {
    let input = validated_hotfolder(&state, request, Some(id)).await?;
    let value = state
        .database
        .update_hotfolder(id, input)
        .await
        .map_err(|error| {
            store_error(
                error,
                "hotfolder.not_found",
                "Hotfolder not found",
                StoreErrorKind::Duplicate,
                TAKEN,
                TAKEN_MESSAGE,
            )
        })?;
    // The watcher holds the old path and enabled flag, so it has to be recreated.
    state.intake.hotfolders.stop(id).await;
    state.intake.hotfolders.start(value.clone()).await?;
    Ok(Json(value))
}

#[utoipa::path(delete, path = "/api/v1/hotfolders/{id}", tag = "configuration", params(("id" = rd_core::HotFolderId, Path)), responses((status = 200, body = crate::dto::MessageResponse), (status = 404)))]
pub async fn delete_hotfolder(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<rd_core::HotFolderId>,
) -> Result<Json<crate::dto::MessageResponse>, ApiError> {
    state.database.delete_hotfolder(id).await.map_err(|error| {
        store_error(
            error,
            "hotfolder.not_found",
            "Hotfolder not found",
            StoreErrorKind::InUse,
            "hotfolder.in_use",
            "The hotfolder is still in use",
        )
    })?;
    state.intake.hotfolders.stop(id).await;
    Ok(Json(crate::dto::MessageResponse::new(
        "hotfolder.deleted",
        "Hotfolder deleted",
    )))
}
