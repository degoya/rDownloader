//! The session inventory: what is signed in, and how to sign it out.
//!
//! A person who suspects something has their password needs two things, in this order: to see
//! what is currently signed in, and to end all of it but the browser they are sitting at. The
//! second is the reason the first exists, and it is why "sign out everywhere else" keeps the
//! caller's own session — an action that also signs you out leaves you unable to check whether
//! it worked.

use axum::{extract::State, http::HeaderMap};
use rd_api_core::extract::{Json, Path};

use crate::{
    ApiError, AppState,
    dto::{MessageResponse, SessionRenewal},
};

/// Marks the caller's own row so the interface can label it and refuse to end it by accident.
fn mark_current(sessions: &mut [rd_core::Session], current: Option<rd_core::SessionId>) {
    for session in sessions.iter_mut() {
        session.current = current.is_some_and(|id| id == session.id);
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/sessions",
    tag = "security",
    responses((status = 200, body = Vec<rd_core::Session>))
)]
pub async fn list_sessions(
    State(state): State<AppState>,
    audit: crate::audit::AuditContext,
) -> Result<Json<Vec<rd_core::Session>>, ApiError> {
    let current = audit.session_id();
    let mut sessions = state
        .database
        .list_sessions(state.access.auth.session_limits())
        .await?;
    mark_current(&mut sessions, current);
    Ok(Json(sessions))
}

#[utoipa::path(
    delete,
    path = "/api/v1/sessions/{id}",
    tag = "security",
    params(("id" = String, Path,)),
    responses(
        (status = 200, body = MessageResponse),
        (status = 404, description = "No live session with that id", body = crate::error::ErrorBody),
    )
)]
pub async fn revoke_session(
    State(state): State<AppState>,
    audit: crate::audit::AuditContext,
    Path(id): Path<rd_core::SessionId>,
) -> Result<Json<MessageResponse>, ApiError> {
    // Ending your own session from this endpoint is allowed: it is a sign-out, and refusing it
    // would be a rule the caller has to discover rather than a protection.
    if !state.database.revoke_session(id).await? {
        return Err(ApiError::not_found(
            "session.not_found",
            "No live session with that id",
        ));
    }
    // Ending somebody's access is a change to who may use the service (RD-1560-16).
    crate::audit::record(
        &state,
        crate::audit::AuditEvent::success(rd_core::AuditAction::SessionRevoked)
            .by(&audit)
            .target("session", id)
            .detail("scope", "one"),
    )
    .await;
    Ok(Json(MessageResponse::new(
        "session.revoked",
        "Session ended",
    )))
}

#[utoipa::path(
    post,
    path = "/api/v1/sessions/revoke-others",
    tag = "security",
    responses((status = 200, body = MessageResponse))
)]
pub async fn revoke_other_sessions(
    State(state): State<AppState>,
    audit: crate::audit::AuditContext,
) -> Result<Json<MessageResponse>, ApiError> {
    // Without a session of its own — a machine token calling this — every session ends, which
    // is the correct reading of "everywhere else" for a caller that has none.
    let ended = state
        .database
        .revoke_other_sessions(audit.session_id())
        .await?;
    // One record for the sweep, with how many it ended (RD-1560-16).
    crate::audit::record(
        &state,
        crate::audit::AuditEvent::success(rd_core::AuditAction::SessionRevoked)
            .by(&audit)
            .detail("scope", "others")
            .detail("count", ended),
    )
    .await;
    Ok(Json(
        MessageResponse::new("session.others_revoked", "Other sessions ended")
            .with_param("count", ended.to_string()),
    ))
}

/// Dismisses the notice that a session was ended because its cookie was used in two places.
#[utoipa::path(
    delete,
    path = "/api/v1/sessions/copied",
    tag = "security",
    responses((status = 200, body = MessageResponse))
)]
pub async fn dismiss_copied_session(
    State(state): State<AppState>,
) -> Result<Json<MessageResponse>, ApiError> {
    state.access.auth.dismiss_copied(&state).await?;
    Ok(Json(MessageResponse::new(
        "session.notice_dismissed",
        "Notice dismissed",
    )))
}

/// Hands the browser a new cookie for a session that stays signed in, once a day.
///
/// The old cookie holds until the new one is used, so an answer that got lost costs nothing. A
/// cookie that comes back long after it was replaced ends the session. Only a cookie counts here,
/// never a bearer token.
#[utoipa::path(
    post,
    path = "/api/v1/auth/session/renew",
    tag = "auth",
    responses(
        (status = 200, body = SessionRenewal),
        (status = 401, description = "The cookie opens no session", body = crate::error::ErrorBody),
        (status = 403, description = "Sent by a page of another site", body = crate::error::ErrorBody),
    )
)]
pub async fn renew_session(
    State(state): State<AppState>,
    uri: axum::http::Uri,
    headers: HeaderMap,
) -> Result<axum::response::Response, ApiError> {
    use axum::response::IntoResponse;

    let host = rd_api_core::auth::request_host(&uri, &headers);
    rd_api_core::auth::refuse_foreign_cookie_request(&state, host.as_deref(), &headers).await?;
    let Some(renewed) = state.access.auth.renew_session(&state, &headers).await? else {
        return Err(ApiError::unauthorized(
            "auth.session_required",
            "Sign in to continue",
        ));
    };
    let mut response = Json(SessionRenewal {
        stays_signed_in: renewed.stays,
        renewed: renewed.cookie.is_some(),
    })
    .into_response();
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    if let Some(cookie) = renewed.cookie {
        response
            .headers_mut()
            .insert(axum::http::header::SET_COOKIE, cookie);
    }
    Ok(response)
}

/// What a sign-out answers.
#[derive(serde::Serialize, utoipa::ToSchema)]
pub struct LogoutResponse {
    pub message: String,
    pub code: String,
    /// Kept from the answer this replaced (`MessageResponse`), so a client of 1.8 reads the same
    /// shape; a sign-out has no parameters, so it is always empty and never serialised.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub params: rd_api_core::error::MessageParams,
    /// Where to send the browser to sign out at the identity provider as well: present only when
    /// *sign out at the provider too* is on (D5, RD-190-15). The local session is already ended
    /// when this is handed out, so not following it leaves nothing signed in here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_logout_url: Option<String>,
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/logout",
    tag = "security",
    responses((status = 200, body = LogoutResponse))
)]
pub async fn logout(
    State(state): State<AppState>,
    audit: crate::audit::AuditContext,
    headers: HeaderMap,
) -> Result<axum::response::Response, ApiError> {
    use axum::response::IntoResponse;

    let session = state.access.auth.logout(&state, &headers).await?;
    // Only for a caller that had a session: an anonymous request to this public route learns
    // nothing about the provider from it.
    let provider_logout_url = match session {
        Some(_) => crate::oidc_handlers::provider_logout_url(&state).await,
        None => None,
    };
    let mut event = crate::audit::AuditEvent::success(rd_core::AuditAction::Logout).by(&audit);
    // The route is public, so no middleware named the actor: the session that ended is it.
    if let Some(id) = session {
        event = event
            .actor(crate::audit::Actor::session(id.to_string()))
            .target("session", id);
    }
    if provider_logout_url.is_some() {
        event = event.detail("provider", true);
    }
    crate::audit::record(&state, event).await;
    let expired = crate::AuthService::expired_cookie(state.access.proxy.read().await.base_path());
    let mut response = Json(LogoutResponse {
        message: "Signed out".to_owned(),
        code: "auth.logged_out".to_owned(),
        params: rd_api_core::error::MessageParams::default(),
        provider_logout_url,
    })
    .into_response();
    response.headers_mut().insert(
        axum::http::header::SET_COOKIE,
        // A base path that is no header value could not have carried the sign-in cookie
        // either; the root is then the only place a cookie can be.
        axum::http::HeaderValue::from_str(&expired).unwrap_or_else(|_| {
            axum::http::HeaderValue::from_static(
                "rd_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0",
            )
        }),
    );
    Ok(response)
}
