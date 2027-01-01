//! Asking the machine that runs the container for an update (RD-1760-04): what
//! `POST /api/v1/system/update/request` does.
//!
//! rDownloader cannot replace its own container and has no right to Docker. It writes the backup
//! every update has before it, then leaves a note with the offered version for the update helper
//! (`rd_update::helper`), which runs the steps set down on the host. The version is the signed
//! manifest's; nothing a caller sends reaches the note.
//!
//! Only a signed-in session with the password typed again, or a sign-in with a passkey or through
//! the identity provider a moment ago, may ask. A token never may, whatever its areas, and while
//! the sign-in is switched off nobody may: there would be no password to ask for.

use std::net::IpAddr;

use rd_core::{AuditAction, AuditActorKind};
use rd_update::helper::Readiness;

use crate::audit::{AuditContext, AuditEvent};
use crate::dto::{UpdateHelperRequest, UpdateInstallStatus, UpdateStatusResponse};
use crate::pre_update_service::PreUpdateRequest;
use crate::update_install_service::{STARTING, agreed_transfers, offered_release};
use crate::{ApiError, AppState};

const ACTION: AuditAction = AuditAction::UpdateInstallStarted;

/// The update status, saying of a helper nobody may ask that the sign-in is off.
pub async fn status(state: &AppState) -> UpdateStatusResponse {
    let mut status = state.admin.updates.status().await;
    if state.access.auth.disabled()
        && let Some(helper) = &mut status.helper
    {
        helper.state = "sign_in_off".to_owned();
        helper.until = None;
    }
    status
}

/// Checks who asks and whether an update can start, begins with the backup and answers with the
/// status it begins in.
///
/// # Errors
///
/// `403` and `401` for a caller who may not ask, `409` with a stable code when no update can
/// start now.
pub async fn start(
    state: &AppState,
    request: UpdateHelperRequest,
    audit: &AuditContext,
    client: IpAddr,
) -> Result<UpdateInstallStatus, ApiError> {
    if state.access.auth.disabled() {
        rd_api_core::step_up::note_refusal(state, audit, client, ACTION, "sign_in_off").await;
        return Err(ApiError::conflict(
            "update.helper_sign_in_off",
            "With the sign-in switched off nobody can ask for an update here",
        ));
    }
    if audit.actor.kind != AuditActorKind::Session {
        rd_api_core::step_up::note_refusal(state, audit, client, ACTION, "session").await;
        return Err(ApiError::forbidden(
            "auth.step_up_session_required",
            "Only a signed-in session can do this, with the password typed again",
        ));
    }
    rd_api_core::step_up::require_new_access(
        state,
        audit,
        client,
        request.password.as_deref(),
        ACTION,
    )
    .await?;

    let _starting = STARTING.lock().await;
    let updates = &state.admin.updates;
    ready(updates.helper_readiness())?;
    if updates.install_busy() {
        return Err(ApiError::conflict(
            "update.install_running",
            "An update is already being installed",
        ));
    }
    let (target, schema_change, _) = offered_release(state).await?;
    let active = agreed_transfers(state, request.allow_active)?;

    updates.set_progress("preparing", &target, None);
    crate::audit::record(
        state,
        AuditEvent::success(ACTION)
            .by(audit)
            .client(client)
            .target("update", &target)
            .detail("from_version", updates.current_version())
            .detail("install_kind", updates.install_kind().as_str())
            .detail("schema_change", schema_change)
            .detail("active_downloads", active)
            .detail("automatic", false),
    )
    .await;
    tracing::info!(target = %target, "an update was asked for; writing the backup before it");
    let task_state = state.clone();
    let task_audit = audit.clone();
    tokio::spawn(async move {
        let updates = &task_state.admin.updates;
        match run(&task_state, &target, schema_change, &task_audit).await {
            Ok(()) => updates.set_progress("handed", &target, None),
            Err(error) => {
                tracing::error!(code = error.code(), error = %error.message(), "the update helper was not asked; the running version stays");
                updates.set_progress("failed", &target, Some(error.code().to_owned()));
            }
        }
    });
    state
        .admin
        .updates
        .install_status()
        .ok_or_else(|| ApiError::from(anyhow::anyhow!("the update's progress was not recorded")))
}

/// The backup, then the note. The helper is looked at again in between: the backup of a large
/// database takes minutes, and the daily run may have come close meanwhile.
async fn run(
    state: &AppState,
    target: &str,
    schema_change: bool,
    audit: &AuditContext,
) -> Result<(), ApiError> {
    crate::pre_update_service::prepare(
        state,
        PreUpdateRequest {
            target_version: target.to_owned(),
            schema_change,
            // The stored offer's, which is the manifest this release was offered from.
            plugin_contracts: None,
        },
        audit,
    )
    .await?;
    let updates = &state.admin.updates;
    ready(updates.helper_readiness())?;
    updates.ask_helper(target).map_err(|error| {
        ApiError::conflict("update.helper_folder_not_writable", format!("{error:#}"))
    })?;
    tracing::info!(target = %target, "the update helper was asked for the update");
    Ok(())
}

fn ready(helper: Option<Readiness>) -> Result<(), ApiError> {
    let (code, message) = match helper {
        Some(Readiness::Ready) => return Ok(()),
        None => ("update.helper_missing", "No update helper is set up"),
        Some(Readiness::Silent) => (
            "update.helper_silent",
            "The update helper gives no sign of life",
        ),
        Some(Readiness::Outdated) => (
            "update.helper_outdated",
            "The update helper's script does not fit this version",
        ),
        Some(Readiness::Setup) => (
            "update.helper_setup",
            "The update helper refuses to run until its setup is put right",
        ),
        Some(Readiness::Busy) => ("update.helper_busy", "Another update is running"),
        Some(Readiness::QuietTime) => (
            "update.helper_quiet_time",
            "The daily update runs about now",
        ),
        Some(Readiness::RateLimit) => (
            "update.helper_rate_limit",
            "The last update was only a moment ago",
        ),
    };
    Err(ApiError::conflict(code, message))
}
