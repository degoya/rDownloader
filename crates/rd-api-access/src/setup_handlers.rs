//! First-run setup wizard state.
//!
//! The wizard has no state machine of its own: completion is *derived* from what the install
//! actually has. An explicit flag is stored once the user finishes the wizard, but an install
//! that already owns a storage root counts as complete regardless — that is what keeps existing
//! installs (and anyone who abandoned the wizard after the mandatory storage step) from ever
//! seeing it again, without a migration.

use axum::extract::State;
use rd_api_core::auth::WIZARD_COMPLETED_SETTING;
use rd_api_core::extract::Json;

use crate::{ApiError, AppState, dto::MessageResponse, dto::SetupStatus};

/// Reads the stored "user finished the wizard" flag.
async fn wizard_flag(state: &AppState) -> Result<bool, ApiError> {
    Ok(state
        .database
        .get_setting(WIZARD_COMPLETED_SETTING)
        .await?
        .and_then(|value| value.as_bool())
        .unwrap_or(false))
}

/// Whether a restore left the second factor behind and nobody has set up a new one since.
async fn second_factor_lost(state: &AppState) -> Result<bool, ApiError> {
    let noted = state
        .database
        .get_setting(rd_db::copy_references::SECOND_FACTOR_LOST)
        .await?
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    Ok(noted
        && !state
            .database
            .list_mfa_credentials()
            .await?
            .iter()
            .any(|credential| credential.confirmed_at.is_some()))
}

/// Takes the time zone the first setup sends (RD-1650-19): the one the browser named, or the one the
/// person chose instead. Only on a new installation -- no storage root, the wizard not finished, no
/// zone stored --, since a reset password opens the setup of an old one again, and only a zone this
/// service knows. The password is set by then, so a failure is a line in the log and no more.
pub(crate) async fn adopt_timezone(state: &AppState, timezone: &str) {
    match store_timezone(state, timezone).await {
        Ok(true) => tracing::info!(timezone, "the setup chose the time zone"),
        Ok(false) => tracing::debug!("the setup left the time zone as it is"),
        Err(error) => {
            tracing::warn!(
                code = error.code(),
                "the setup could not store the time zone"
            );
        }
    }
}

async fn store_timezone(state: &AppState, timezone: &str) -> Result<bool, ApiError> {
    if rd_core::IanaZone::parse(timezone).is_err()
        || wizard_flag(state).await?
        || !state.database.list_storage_roots().await?.is_empty()
    {
        return Ok(false);
    }
    let turn = state.admin.settings_turn.take().await;
    let stored = state
        .database
        .get_setting(rd_db::SERVICE_SETTINGS_KEY)
        .await?;
    if stored.is_some_and(|document| document.get("bandwidth_timezone").is_some()) {
        return Ok(false);
    }
    let before = rd_api_core::settings_store::read_settings(state).await?;
    let mut settings = before.clone();
    settings.bandwidth_timezone = timezone.to_owned();
    state
        .database
        .set_setting(
            rd_db::SERVICE_SETTINGS_KEY.to_owned(),
            serde_json::to_value(&settings).map_err(anyhow::Error::new)?,
        )
        .await?;
    rd_api_core::settings_change::announce(&state.database, Some(&before), &settings);
    drop(turn);
    state.scheduler.reload_bandwidth().await?;
    Ok(true)
}

#[utoipa::path(get, path = "/api/v1/setup/status", tag = "system", responses((status = 200, body = SetupStatus)))]
pub async fn setup_status(State(state): State<AppState>) -> Result<Json<SetupStatus>, ApiError> {
    let roots = state.database.list_storage_roots().await?;
    let storage_roots = roots.len() as u32;
    // Counted from the roots already loaded rather than a second query. Misconfigured, not
    // missing — the readiness card flags it without calling the install unfinished.
    let probe = rd_files::PersistenceProbe::detect();
    let ephemeral_storage_roots = roots
        .iter()
        .filter(|root| {
            probe.classify(std::path::Path::new(&root.path)) == rd_files::PathPersistence::Ephemeral
        })
        .count() as u32;
    let categories = state.database.list_categories().await?.len() as u32;
    let capture_agents = state
        .database
        .list_capture_tokens(&[rd_core::CAPTURE_SCOPE])
        .await?
        .len() as u32;
    let accounts = state.database.list_accounts().await?.len() as u32;
    let usenet_servers = state.database.list_usenet_servers().await?.len() as u32;

    Ok(Json(SetupStatus {
        // A storage root is the one mandatory outcome of the wizard, so its presence is
        // sufficient evidence that setup happened — with or without the flag.
        wizard_completed: wizard_flag(&state).await? || storage_roots > 0,
        storage_roots,
        ephemeral_storage_roots,
        categories,
        capture_agents,
        accounts,
        usenet_servers,
        second_factor_lost: second_factor_lost(&state).await?,
        // Absolute, because a storage root has to be: the configured directory may be relative
        // to the working directory, and the client cannot resolve that. Falls back to the
        // unresolved path if canonicalisation fails rather than suggesting nothing.
        suggested_storage_path: {
            let configured = state.scheduler.downloads_directory();
            dunce::canonicalize(configured)
                .unwrap_or_else(|_| configured.to_path_buf())
                .to_string_lossy()
                .into_owned()
        },
    }))
}

#[utoipa::path(post, path = "/api/v1/setup/complete", tag = "system", responses((status = 200, body = MessageResponse)))]
pub async fn complete_setup(
    State(state): State<AppState>,
) -> Result<Json<MessageResponse>, ApiError> {
    state
        .database
        .set_setting(
            WIZARD_COMPLETED_SETTING.to_owned(),
            serde_json::Value::Bool(true),
        )
        .await?;
    Ok(Json(MessageResponse::new(
        "setup.wizard_completed",
        "Setup wizard completed",
    )))
}
