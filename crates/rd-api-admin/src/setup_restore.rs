//! Restoring a full backup into an installation nobody set up yet (RD-1720-06): the setup
//! assistant's second way, before anybody can sign in.
//!
//! It is as open as setting the first password, and no longer: every step looks whether the
//! installation is untouched, and the restore itself holds the setup's turn
//! (`rd_api_core::auth::FirstSetupTurn`) from before its checks until the service has started
//! again. In between:
//!
//! * **One attempt at a time.** Opening one hands out a random id that every further step sends
//!   back; opening another ends the one before with its upload, so two never share a file or a
//!   preview. While a step runs nobody can take over.
//! * **Bounded.** An upload and an archive on this machine have a largest size, a chunk is only
//!   read once its attempt is known and has to arrive in time, reading and checking have a
//!   deadline and end when nobody waits for them any more, and an attempt left alone goes.
//! * **The passphrase is guessed as slowly as a password**: the sign-in limiter, a miss counted.
//! * **Nothing is unpacked unread.** The restore takes only what a preview of the same attempt
//!   read to its end, seals and digests included; nothing outside the restore folders changes
//!   before every check has passed.
//! * **A path says nothing about this machine**: whatever is wrong with it, the answer is one. The
//!   one thing somebody with a readable backup does learn is which of its storage locations exist
//!   here; the assistant asks for the others.
//! * **Nobody gets it by being early**: a backup without a password does not start without one
//!   chosen here, and nobody stays signed in from the old installation.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use rd_api_core::extract::{Json, Query};
use rd_backup::restore::cutover;
use rd_backup::restore::inspect::ReadLimit;
use rd_core::AuditAction;
use uuid::Uuid;

use crate::audit::{AuditContext, AuditEvent};
use crate::client::ClientAddress;
use crate::dto::RestartRequest;
use crate::restore_dto::{
    RestoreRequest, RestoreSourceRequest, RestoreUploadChunkQuery, SetupRestoreOpenRequest,
    SetupRestorePreviewRequest, SetupRestorePreviewResponse, SetupRestoreRequest,
    SetupRestoreResponse, SetupRestoreResultResponse, SetupRestoreUploadResponse,
};
use crate::restore_service::{self, Busy, Mode, Reach, layout};
use crate::{ApiError, AppState, restore_checks, restore_uploads};

mod attempt;
mod prepare;

use attempt::{Attempt, Previewed, attempt, busy, drop_upload, expire, require_untouched};
pub use attempt::{Soon, Step};

/// The header an attempt is named by.
pub const ATTEMPT_HEADER: &str = "x-setup-restore";
/// The body limit of the upload route; a chunk and nothing beside it.
pub const CHUNK_BODY_LIMIT_BYTES: usize = 8 << 20;
/// The largest archive uploaded without a sign-in.
const MAX_UPLOAD_BYTES: u64 = 16 << 30;
/// The largest archive read from this machine without a sign-in.
const MAX_LOCAL_BYTES: u64 = 64 << 30;
/// How long a preview may read.
const PREVIEW_DEADLINE: Duration = Duration::from_secs(30 * 60);
/// How long the checks before the staging may take; nobody sets this installation up meanwhile.
const CHECK_DEADLINE: Duration = Duration::from_secs(60 * 60);
/// What a step gets beyond the deadline its reading keeps by itself.
const GRACE: Duration = Duration::from_secs(5 * 60);
/// How long a path may take to answer; one on a share that went away never does.
const PATH_DEADLINE: Duration = Duration::from_secs(30);

/// Opens the restore of a full backup into an installation nobody set up yet. Refused once
/// anything is set up. An earlier one that was not finished ends.
#[utoipa::path(
    post,
    path = "/api/v1/setup/restore",
    tag = "auth",
    request_body = SetupRestoreOpenRequest,
    responses(
        (status = 201, body = SetupRestoreResponse),
        (status = 409, body = crate::error::ErrorBody),
        (status = 413, body = crate::error::ErrorBody)
    )
)]
pub async fn open_setup_restore(
    State(state): State<AppState>,
    Json(request): Json<SetupRestoreOpenRequest>,
) -> Result<(StatusCode, Json<SetupRestoreResponse>), ApiError> {
    // On its own: a browser that goes away must not leave the upload of the attempt before behind.
    let opened = tokio::spawn(open(state, request))
        .await
        .map_err(anyhow::Error::from)??;
    Ok((StatusCode::CREATED, Json(opened)))
}

async fn open(
    state: AppState,
    request: SetupRestoreOpenRequest,
) -> Result<SetupRestoreResponse, ApiError> {
    require_untouched(&state).await?;
    if let Some(size) = request.upload_size {
        if size > MAX_UPLOAD_BYTES {
            return Err(ApiError::payload_too_large(
                "backup.restore_upload_too_large",
                "The archive is larger than an upload accepts",
            )
            .with_param("max", MAX_UPLOAD_BYTES));
        }
        crate::restore_room::require_room(layout(&state).data(), size)
            .await
            .map_err(without_whereabouts)?;
    }
    let id = Uuid::new_v4();
    let before = {
        let mut current = attempt();
        if current
            .as_ref()
            .is_some_and(|current| current.running || current.staged.is_some())
        {
            return Err(busy());
        }
        // Running until its upload is there: nobody takes over in between.
        current.replace(Attempt {
            id,
            upload: None,
            previewed: None,
            touched: Instant::now(),
            running: true,
            staged: None,
            expiry: None,
        })
    };
    let step = Step { id };
    let expiry = tokio::spawn(expire(state.clone(), id)).abort_handle();
    step.with(|current| current.expiry = Some(expiry))?;
    drop_upload(&state, before.and_then(Attempt::end)).await;
    if request.upload_size.is_some() {
        let upload = restore_uploads::new_upload(&state).await?;
        step.with(|current| current.upload = Some(upload))?;
    }
    Ok(SetupRestoreResponse {
        attempt: id.to_string(),
        chunk_limit: CHUNK_BODY_LIMIT_BYTES as u64,
    })
}

/// Appends a chunk to the archive of a new installation's restore.
#[utoipa::path(
    put,
    path = "/api/v1/setup/restore/upload",
    tag = "auth",
    params(
        ("x-setup-restore" = String, Header, description = "The attempt the restore was opened with"),
        RestoreUploadChunkQuery
    ),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses(
        (status = 200, body = SetupRestoreUploadResponse),
        (status = 409, body = crate::error::ErrorBody),
        (status = 413, body = crate::error::ErrorBody)
    )
)]
pub async fn append_setup_restore(
    State(state): State<AppState>,
    step: Step,
    Query(query): Query<RestoreUploadChunkQuery>,
    headers: HeaderMap,
    Soon(bytes): Soon<Bytes>,
) -> Result<Json<SetupRestoreUploadResponse>, ApiError> {
    rd_api_core::input_checks::require_media_type(&headers, "application/octet-stream")?;
    let upload = step
        .with(|current| {
            current.previewed = None;
            current.upload.clone()
        })?
        .ok_or_else(unusable)?;
    let size = restore_uploads::append(&state, &upload, query.offset, &bytes, MAX_UPLOAD_BYTES)
        .await
        .map_err(without_whereabouts)?;
    Ok(Json(SetupRestoreUploadResponse { size }))
}

/// The one answer about an archive that cannot be read, whatever the reason: before anybody
/// signed in, nothing here tells what lies where on this machine.
fn unusable() -> ApiError {
    ApiError::bad_request(
        "backup.setup_archive_unusable",
        "There is no full backup of rDownloader to read there",
    )
}

fn without_whereabouts(error: ApiError) -> ApiError {
    match error.code() {
        "backup.restore_source_missing"
        | "backup.restore_source_not_absolute"
        | "backup.restore_not_archive"
        | "backup.restore_failed" => unusable(),
        // Without the numbers it carries for somebody signed in.
        "backup.restore_no_space" => ApiError::conflict(
            "backup.setup_no_space",
            "The data directory has not enough free space for the restore",
        ),
        _ => error,
    }
}

/// The archive at `source` with its size and time, once it is one that may be read here.
async fn archive_of(
    state: &AppState,
    source: &RestoreSourceRequest,
) -> Result<(u64, Option<std::time::SystemTime>), ApiError> {
    let look = async {
        let path: PathBuf = restore_service::resolve_source(state, source).await?;
        tokio::fs::metadata(&path).await.map_err(|_| unusable())
    };
    let metadata = tokio::time::timeout(PATH_DEADLINE, look)
        .await
        .map_err(|_| unusable())??;
    if metadata.len() > MAX_LOCAL_BYTES {
        return Err(unusable());
    }
    Ok((metadata.len(), metadata.modified().ok()))
}

/// Before anything looks at the archive: the answer must not depend on what lies there.
fn require_passphrase(passphrase: &str) -> Result<(), ApiError> {
    if passphrase.is_empty() {
        return Err(ApiError::bad_request(
            "backup.restore_passphrase_required",
            "Enter the passphrase the backup was made with",
        ));
    }
    Ok(())
}

fn too_slow() -> ApiError {
    ApiError::conflict("backup.setup_too_slow", "Reading the archive took too long")
}

/// Runs a step that opens an archive behind the sign-in limiter: a wrong passphrase counts like
/// a wrong password.
async fn limited<T>(
    state: &AppState,
    client: std::net::IpAddr,
    work: impl Future<Output = Result<T, ApiError>>,
) -> Result<T, ApiError> {
    let _attempt = state.access.auth.gate(client).await?;
    let result = work.await.map_err(without_whereabouts);
    if let Err(error) = &result
        && error.code() == "backup.restore_passphrase_wrong"
    {
        state.access.auth.note_failed_login(client).await;
    }
    result
}

/// Reads the whole archive with the passphrase and describes it; writes nothing.
#[utoipa::path(
    post,
    path = "/api/v1/setup/restore/preview",
    tag = "auth",
    params(("x-setup-restore" = String, Header, description = "The attempt the restore was opened with")),
    request_body = SetupRestorePreviewRequest,
    responses(
        (status = 200, body = SetupRestorePreviewResponse),
        (status = 400, body = crate::error::ErrorBody),
        (status = 403, body = crate::error::ErrorBody),
        (status = 409, body = crate::error::ErrorBody),
        (status = 429, body = crate::error::ErrorBody)
    )
)]
pub async fn preview_setup_restore(
    State(state): State<AppState>,
    step: Step,
    audit: AuditContext,
    client: ClientAddress,
    Soon(Json(request)): Soon<Json<SetupRestorePreviewRequest>>,
) -> Result<Json<SetupRestorePreviewResponse>, ApiError> {
    let upload = step.with(|current| {
        current.previewed = None;
        current.upload.clone()
    })?;
    require_passphrase(&request.passphrase)?;
    let source = match request.path {
        Some(path) if !Reach::ThisMachine.allows(&path) => return Err(unusable()),
        Some(path) => RestoreSourceRequest {
            path: Some(path),
            ..RestoreSourceRequest::default()
        },
        None => RestoreSourceRequest {
            upload_id: Some(upload.ok_or_else(unusable)?),
            ..RestoreSourceRequest::default()
        },
    };
    let limit = ReadLimit::until(Instant::now() + PREVIEW_DEADLINE);
    let _wanted = limit.while_wanted();
    // On its own, so the step and its place at the limiter last as long as the reading does. It
    // ends early when this request does.
    tokio::spawn(async move {
        let _busy = Busy::take()?;
        let (preview, stamp) = limited(&state, client.0, async {
            let stamp = archive_of(&state, &source).await?;
            let passphrase = &request.passphrase;
            // The reading keeps its own limit; this is for a disk that does not answer at all,
            // which must not hold the step until the next start.
            let preview = crate::restore_handlers::preview(
                &state,
                &audit,
                &source,
                passphrase,
                Reach::ThisMachine,
                limit,
            );
            tokio::time::timeout(PREVIEW_DEADLINE + GRACE, preview)
                .await
                .map_err(|_| too_slow())?
                .map(|preview| (preview, stamp))
        })
        .await?;
        step.with(|current| current.previewed = Some(Previewed { source, stamp }))?;
        let downloads = state.scheduler.downloads_directory();
        Ok(Json(SetupRestorePreviewResponse {
            preview,
            suggested_storage_path: dunce::canonicalize(downloads)
                .unwrap_or_else(|_| downloads.to_path_buf())
                .to_string_lossy()
                .into_owned(),
        }))
    })
    .await
    .map_err(anyhow::Error::from)?
}

/// Checks the archive the preview read, puts it in place of this empty installation and restarts
/// the service. Signing in afterwards takes the password from the backup.
#[utoipa::path(
    post,
    path = "/api/v1/setup/restore/start",
    tag = "auth",
    params(("x-setup-restore" = String, Header, description = "The attempt the restore was opened with")),
    request_body = SetupRestoreRequest,
    responses(
        (status = 200, body = SetupRestoreResultResponse),
        (status = 400, body = crate::error::ErrorBody),
        (status = 403, body = crate::error::ErrorBody),
        (status = 409, body = crate::error::ErrorBody),
        (status = 422, body = crate::error::ErrorBody),
        (status = 429, body = crate::error::ErrorBody)
    )
)]
pub async fn start_setup_restore(
    State(state): State<AppState>,
    step: Step,
    audit: AuditContext,
    client: ClientAddress,
    Soon(Json(request)): Soon<Json<SetupRestoreRequest>>,
) -> Result<Json<SetupRestoreResultResponse>, ApiError> {
    require_passphrase(&request.passphrase)?;
    prepare::require_this_machine(&request.mappings)?;
    let previewed = step
        .with(|current| current.previewed.clone())?
        .ok_or_else(preview_first)?;
    // On its own, so a browser that goes away does not stop it halfway.
    tokio::spawn(async move {
        let request = RestoreRequest {
            source: previewed.source,
            passphrase: request.passphrase,
            mappings: request.mappings,
            // Only for a backup without one; nobody is signed in to confirm anything.
            password: request.new_password,
        };
        limited(&state, client.0, async {
            if archive_of(&state, &request.source).await? != previewed.stamp {
                return Err(preview_first());
            }
            restore(&state, &step, &audit, client.0, &request).await
        })
        .await
    })
    .await
    .map_err(anyhow::Error::from)?
    .map(Json)
}

fn preview_first() -> ApiError {
    ApiError::conflict(
        "backup.setup_preview_first",
        "Look at what the backup holds before restoring it",
    )
}

async fn restore(
    state: &AppState,
    step: &Step,
    audit: &AuditContext,
    client: std::net::IpAddr,
    request: &RestoreRequest,
) -> Result<SetupRestoreResultResponse, ApiError> {
    let turn = state.access.auth.take_first_setup(state).await?;
    let _busy = Busy::take()?;
    if cutover::read_marker(&layout(state))?.is_some() {
        return Err(ApiError::conflict(
            "backup.restore_pending_exists",
            "A restore is already waiting for the next start",
        ));
    }
    // The unpacking ends itself at the deadline; the rest gets a little longer.
    let limit = ReadLimit::until(Instant::now() + CHECK_DEADLINE);
    let mut minted = Vec::new();
    let checking = restore_service::check_within(
        state,
        audit,
        request,
        Mode::Restore,
        Reach::ThisMachine,
        limit,
        &mut minted,
    );
    let checked = tokio::time::timeout(CHECK_DEADLINE + GRACE, checking).await;
    let Ok(checked) = checked else {
        restore_checks::forget_minted(state, &minted).await;
        return Err(too_slow());
    };
    let mut checked = checked?;
    if !checked.report.ok {
        prepare::give_up(state, &checked).await;
        return Ok(SetupRestoreResultResponse {
            state: "refused".to_owned(),
            how: None,
            report: checked.report,
        });
    }
    let mut made = Vec::new();
    let staged = match prepare::prepare(&mut checked, request.password.as_deref(), &mut made).await
    {
        Ok(()) => restore_service::stage(state, audit, checked, true).await,
        Err(error) => {
            prepare::give_up(state, &checked).await;
            Err(error)
        }
    };
    let (_, report) = match staged {
        Ok(staged) => staged,
        Err(error) => {
            prepare::remove_made(&made).await;
            return Err(error);
        }
    };
    step.with(|current| current.staged = Some(turn))?;
    crate::audit::record(
        state,
        AuditEvent::success(AuditAction::SetupCompleted)
            .by(audit)
            .client(client)
            .detail("way", "backup"),
    )
    .await;
    let restart = RestartRequest { allow_active: true };
    let (state_name, how) = match crate::restart_service::begin(state, restart, audit, false).await
    {
        Ok(started) if started.how == "manual" => ("restart_needed", Some(started.how)),
        Ok(started) => ("restarting", Some(started.how)),
        Err(error) => {
            tracing::warn!(error = %error.message(), "the restored installation waits for a restart by hand");
            ("restart_needed", None)
        }
    };
    Ok(SetupRestoreResultResponse {
        state: state_name.to_owned(),
        how,
        report,
    })
}

/// Ends the restore of a new installation, with what was uploaded.
#[utoipa::path(
    delete,
    path = "/api/v1/setup/restore",
    tag = "auth",
    params(("x-setup-restore" = String, Header, description = "The attempt the restore was opened with")),
    responses((status = 204), (status = 409, body = crate::error::ErrorBody))
)]
pub async fn close_setup_restore(
    State(state): State<AppState>,
    step: Step,
) -> Result<StatusCode, ApiError> {
    // On its own, as the opening is.
    tokio::spawn(async move {
        let gone = attempt().take().and_then(Attempt::end);
        drop(step);
        drop_upload(&state, gone).await;
    })
    .await
    .map_err(anyhow::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}
