//! The one attempt of a new installation's restore: who has it, whether a step of it runs, and
//! when it goes.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use axum::extract::{FromRequest, FromRequestParts, Request};
use axum::http::{HeaderMap, request::Parts};
use axum::response::{IntoResponse, Response};
use rd_api_core::auth::{FirstSetupTurn, installation_untouched};
use rd_api_core::background::pause;
use uuid::Uuid;

use super::ATTEMPT_HEADER;
use crate::restore_dto::RestoreSourceRequest;
use crate::{ApiError, AppState, restore_uploads};

/// How long an attempt lies without a step before it goes.
const IDLE: Duration = Duration::from_secs(15 * 60);

/// How long the body of one request may take to arrive; a chunk is 8 MiB.
const BODY_DEADLINE: Duration = Duration::from_secs(2 * 60);

/// The archive a preview read to its end, and how it lay there.
#[derive(Clone)]
pub(super) struct Previewed {
    pub(super) source: RestoreSourceRequest,
    pub(super) stamp: (u64, Option<std::time::SystemTime>),
}

pub(super) struct Attempt {
    pub(super) id: Uuid,
    pub(super) upload: Option<String>,
    pub(super) previewed: Option<Previewed>,
    pub(super) touched: Instant,
    /// A step is running; nobody takes over meanwhile.
    pub(super) running: bool,
    /// Held from the staging on: nothing sets this installation up any more before it starts
    /// again.
    pub(super) staged: Option<FirstSetupTurn>,
    /// The task that takes the attempt away once it was left alone.
    pub(super) expiry: Option<tokio::task::AbortHandle>,
}

impl Attempt {
    /// Ends it; what is left to remove is the upload.
    pub(super) fn end(self) -> Option<String> {
        if let Some(expiry) = self.expiry {
            expiry.abort();
        }
        self.upload
    }
}

static ATTEMPT: Mutex<Option<Attempt>> = Mutex::new(None);

pub(super) fn attempt() -> MutexGuard<'static, Option<Attempt>> {
    ATTEMPT.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn busy() -> ApiError {
    ApiError::conflict(
        "backup.restore_busy",
        "Another restore step is running; try again when it finished",
    )
}

/// A request body that arrives in time. The attempt's step has begun by then, and nobody else gets
/// a turn meanwhile, so a sender that stalls must not hold it.
pub struct Soon<T>(pub T);

impl<T: FromRequest<AppState>> FromRequest<AppState> for Soon<T> {
    type Rejection = Response;

    async fn from_request(request: Request, state: &AppState) -> Result<Self, Self::Rejection> {
        match tokio::time::timeout(BODY_DEADLINE, T::from_request(request, state)).await {
            Ok(body) => body.map(Self).map_err(IntoResponse::into_response),
            Err(_) => Err(ApiError::conflict(
                "backup.setup_stalled",
                "The request took too long to arrive",
            )
            .into_response()),
        }
    }
}

/// A step of the attempt a request names. Extracted before the body, so a request without a
/// known attempt never gets its body read. The step ends when this is dropped.
pub struct Step {
    pub(super) id: Uuid,
}

impl FromRequestParts<AppState> for Step {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        require_untouched(state).await?;
        Self::begin(&parts.headers)
    }
}

impl Step {
    fn begin(headers: &HeaderMap) -> Result<Self, ApiError> {
        let named = headers
            .get(ATTEMPT_HEADER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| Uuid::parse_str(value).ok());
        let mut current = attempt();
        let known = current
            .as_mut()
            .filter(|attempt| Some(attempt.id) == named)
            .ok_or_else(|| {
                ApiError::conflict(
                    "backup.setup_attempt_over",
                    "This restore is over: it was left alone too long, or another one was begun",
                )
            })?;
        if known.running || known.staged.is_some() {
            return Err(busy());
        }
        known.running = true;
        known.touched = Instant::now();
        Ok(Self { id: known.id })
    }

    /// Reads or changes the attempt; it cannot have gone while its step runs.
    pub(super) fn with<T>(&self, apply: impl FnOnce(&mut Attempt) -> T) -> Result<T, ApiError> {
        attempt()
            .as_mut()
            .filter(|attempt| attempt.id == self.id)
            .map(apply)
            .ok_or_else(busy)
    }
}

impl Drop for Step {
    fn drop(&mut self) {
        if let Some(current) = attempt().as_mut().filter(|current| current.id == self.id) {
            current.running = false;
            current.touched = Instant::now();
        }
    }
}

pub(super) async fn require_untouched(state: &AppState) -> Result<(), ApiError> {
    if installation_untouched(state).await? {
        return Ok(());
    }
    Err(ApiError::conflict(
        "auth.setup_completed",
        "Setup has already been completed",
    ))
}

pub(super) async fn drop_upload(state: &AppState, upload: Option<String>) {
    if let Some(id) = upload
        && let Err(error) = restore_uploads::remove(state, &id).await
    {
        tracing::warn!(error = %error.message(), "an upload of the setup could not be removed");
    }
}

/// Takes the attempt `id` away once nobody has touched it for [`IDLE`].
pub(super) async fn expire(state: AppState, id: Uuid) {
    loop {
        let left = match attempt().as_ref().filter(|current| current.id == id) {
            Some(current) if current.staged.is_none() => {
                IDLE.saturating_sub(current.touched.elapsed())
            }
            _ => return,
        };
        if !left.is_zero() {
            if !pause(&state.runtime.shutdown, left).await {
                return;
            }
            continue;
        }
        let gone = {
            let mut current = attempt();
            match current.as_ref() {
                Some(now) if now.id == id && now.running => None,
                Some(now) if now.id == id => current.take(),
                _ => return,
            }
        };
        if let Some(gone) = gone {
            drop_upload(&state, gone.upload).await;
            return;
        }
        // A step that takes longer than the idle time; it touches the attempt at its end.
        if !pause(&state.runtime.shutdown, Duration::from_secs(60)).await {
            return;
        }
    }
}
