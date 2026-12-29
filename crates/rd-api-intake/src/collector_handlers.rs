//! LinkGrabber intake, packages, ordering and enqueueing, and a package's hand-over to a
//! remote-job provider (RD-1440-07).

use axum::{Extension, extract::State, http::StatusCode};
use rd_api_core::auth::Granted;
use rd_api_core::extract::Json;

use crate::{
    ApiError, AppState,
    click_and_load_autostart::Start,
    dto::{CollectorIntakeRequest, CollectorIntakeResponse, MessageResponse},
};

mod candidates;
mod crawl;
mod intake;
pub(crate) mod links;
mod mirrors;
mod packages;
mod remote_job;

pub use candidates::*;
pub(crate) use intake::collector_intake_crawled;
pub use intake::collector_intake_inner;
pub use mirrors::*;
pub use packages::*;
pub use remote_job::*;

#[utoipa::path(post, path = "/api/v1/collector/batches", tag = "collector", request_body = CollectorIntakeRequest, responses((status = 201, body = CollectorIntakeResponse)))]
pub async fn collector_intake(
    State(state): State<AppState>,
    audit: crate::audit::AuditContext,
    Json(request): Json<CollectorIntakeRequest>,
) -> Result<(StatusCode, Json<CollectorIntakeResponse>), ApiError> {
    intake_starting(&state, &audit, request, Start::No).await
}

/// [`collector_intake`] with what becomes of the links after their check, which only the capture
/// door decides (RD-1730-04).
pub(crate) async fn intake_starting(
    state: &AppState,
    audit: &crate::audit::AuditContext,
    mut request: CollectorIntakeRequest,
    start: Start,
) -> Result<(StatusCode, Json<CollectorIntakeResponse>), ApiError> {
    request.source = crate::collector_source_sets::of_caller(audit, request.source);
    let response = intake::collector_intake_starting(state, request, start).await?;
    Ok((StatusCode::CREATED, Json(response)))
}

/// A capture batch with `enqueue` needs `capture:queue` as well (RD-1540-04): queueing is what
/// that right grants the tray's "Add all from LinkGrabber", and a hand-over that queues by itself
/// is the same act. Refused before anything is stored, with the code and the scope
/// `require_capture_scope` names.
///
/// Click'n'Load links (`source` `click_and_load` with `sent_by_page`) start without `enqueue` when the setting
/// `click_and_load_autostart` is on and the token holds `capture:queue`; without that right they
/// are taken all the same, wait in the LinkGrabber, and the answer has `start_withheld`.
#[utoipa::path(post, path = "/api/v1/capture/batches", tag = "capture", request_body = CollectorIntakeRequest, responses((status = 201, body = CollectorIntakeResponse), (status = 400, description = "Invalid links or request metadata"), (status = 401, description = "Capture token missing or revoked"), (status = 403, description = "`enqueue` without `capture:queue` (`auth.scope_insufficient`)")))]
pub async fn capture_intake(
    State(state): State<AppState>,
    audit: crate::audit::AuditContext,
    granted: Option<Extension<Granted>>,
    Json(mut request): Json<CollectorIntakeRequest>,
) -> Result<(StatusCode, Json<CollectorIntakeResponse>), ApiError> {
    let may_queue =
        granted.is_some_and(|Extension(granted)| granted.holds(rd_core::Scope::CaptureQueue));
    if request.enqueue && !may_queue {
        return Err(ApiError::forbidden(
            "auth.scope_insufficient",
            "This token does not hold the scope this route requires",
        )
        .with_param("scope", rd_core::CAPTURE_QUEUE_SCOPE));
    }
    request.source = crate::collector_source_sets::captured(request.source);
    // A hand-over that asks for the queue itself is decided above.
    let start = if request.enqueue {
        Start::No
    } else {
        crate::click_and_load_autostart::of_capture(&state, &request, may_queue).await?
    };
    crate::capture_notice::intake(&state, audit, request, start).await
}

fn message(code: &str, text: &str) -> Json<MessageResponse> {
    Json(MessageResponse::new(code, text))
}
