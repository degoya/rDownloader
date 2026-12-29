//! Sign-in, first-run setup and the pairing of capture agents.

use axum::{
    Extension,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use rd_api_core::extract::{Json, Path};

use crate::{
    ApiError, AppState,
    auth::Granted,
    dto::{
        AuthStatus, CapturePairRequest, CapturePairResponse, LoginRequest, MessageResponse,
        SetupRequest,
    },
};

#[utoipa::path(get, path = "/api/v1/auth/status", tag = "auth", responses((status = 200, body = AuthStatus)))]
pub async fn auth_status(
    State(state): State<AppState>,
    crate::client::ThisMachine(from_this_machine): crate::client::ThisMachine,
    headers: HeaderMap,
) -> Result<Json<AuthStatus>, ApiError> {
    // A caller elsewhere is told the truth about the login it has to pass: the switch only
    // lets this machine in.
    if state.access.auth.disabled_for(from_this_machine) {
        return Ok(Json(AuthStatus {
            setup_required: false,
            restore_offered: rd_api_core::auth::installation_untouched(&state).await?,
            setup_restoring: state.access.auth.first_setup_taken(),
            authenticated: true,
            login_disabled: true,
            passkeys_available: false,
            oidc_available: false,
            oidc_display_name: None,
            password_login: true,
            stay_offered: false,
            stays_signed_in: false,
            signed_in_with: None,
            copied_session_at: None,
        }));
    }
    let configured = state.access.auth.is_configured(&state).await?;
    let session = if configured {
        state.access.auth.current_session(&state, &headers).await
    } else {
        None
    };
    let authenticated = session.is_some();
    let copied_session_at = if authenticated {
        state.access.auth.copied_session_at(&state).await?
    } else {
        None
    };
    // The same reasoning as for the passkey below: the button has to be known to be drawn, and
    // the start route would tell anybody who asked that a provider is configured.
    let provider = crate::oidc_handlers::offered_provider(&state).await?;
    Ok(Json(AuthStatus {
        setup_required: !configured,
        restore_offered: rd_api_core::auth::installation_untouched(&state).await?,
        setup_restoring: state.access.auth.first_setup_taken(),
        authenticated,
        login_disabled: false,
        // Told to an anonymous caller deliberately: the sign-in screen cannot offer a passkey
        // button it does not know to draw, and the alternative — always offering it and
        // failing — teaches people to ignore the button. What it reveals is that this
        // installation has a passkey, which the challenge endpoint would reveal anyway.
        passkeys_available: crate::passkey_handlers::any_passkey_enrolled(&state).await?,
        oidc_available: provider.is_some(),
        oidc_display_name: provider,
        password_login: !rd_api_core::oidc_client::password_login_off(&state).await?,
        stay_offered: state.access.auth.session_limits().stay_signed_in,
        stays_signed_in: session.as_ref().is_some_and(|session| session.stays),
        signed_in_with: session.and_then(|session| session.signed_in_with),
        copied_session_at,
    }))
}

/// Sets the administrator password of an installation that has none, and on a new installation the
/// time zone.
#[utoipa::path(post, path = "/api/v1/auth/setup", tag = "auth", request_body = SetupRequest, responses((status = 200, body = MessageResponse)))]
pub async fn setup(
    State(state): State<AppState>,
    client: crate::client::ClientAddress,
    Json(request): Json<SetupRequest>,
) -> Result<Json<MessageResponse>, ApiError> {
    state.access.auth.setup(&state, &request.password).await?;
    if let Some(timezone) = &request.timezone {
        crate::setup_handlers::adopt_timezone(&state, timezone).await;
    }
    // Who set the first password, and from where: until this moment the installation belonged
    // to whoever reached it first, so the address is the one fact worth having afterwards.
    crate::audit::record(
        &state,
        crate::audit::AuditEvent::success(rd_core::AuditAction::SetupCompleted)
            .actor(crate::audit::Actor::anonymous())
            .client(client.0),
    )
    .await;
    Ok(Json(MessageResponse::new(
        "auth.setup_done",
        "Setup completed",
    )))
}

/// One refused sign-in, recorded.
///
/// `reason` names the *stage* that refused, never the value that was wrong: "password",
/// "password+totp", "locked_out". An audit log of failed sign-ins that quoted the attempts
/// would be a dictionary of near-miss passwords, which is the one thing it must not become.
pub(crate) async fn note_failed_login_audit(
    state: &AppState,
    client: std::net::IpAddr,
    reason: &str,
) {
    crate::audit::record(
        state,
        crate::audit::AuditEvent::failure(rd_core::AuditAction::LoginFailed)
            .actor(crate::audit::Actor::anonymous())
            .client(client)
            .detail("stage", reason),
    )
    .await;
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    tag = "auth",
    request_body = LoginRequest,
    responses(
        (status = 200, body = MessageResponse),
        (status = 429, description = "Too many failed attempts from this address", body = crate::error::ErrorBody),
    )
)]
pub async fn login(
    State(state): State<AppState>,
    client: crate::client::ClientAddress,
    headers: HeaderMap,
    Json(request): Json<LoginRequest>,
) -> Result<Response, ApiError> {
    // Checked before the password, and reported as a refusal rather than a wrong password:
    // telling a locked-out caller "invalid credentials" would leave them guessing at why a
    // password they know is right keeps failing.
    // Held until the verdict is recorded: until then the attempt counts as a failure.
    let _attempt = match state.access.auth.gate(client.0).await {
        Ok(attempt) => attempt,
        Err(refusal) => {
            note_failed_login_audit(&state, client.0, "locked_out").await;
            return Err(refusal);
        }
    };
    // Switched off after a proven sign-in through the identity provider (D3, RD-190-15). Refused
    // before the password is looked at, so the refusal says nothing about it; the password stays
    // the step-up credential everywhere else. Only `rdownloader auth password-login on`, on this
    // machine, turns the form back on.
    if rd_api_core::oidc_client::password_login_off(&state).await? {
        note_failed_login_audit(&state, client.0, "password_login_off").await;
        return Err(ApiError::forbidden(
            "auth.password_login_off",
            "Signing in with the password is switched off; sign in through the identity provider",
        ));
    }

    // The password is checked first and its result held, so a wrong password and a wrong code
    // take the same path and the same time. Refusing early on the password would make the two
    // distinguishable, and an attacker who can tell which half failed has halved the problem.
    let password_hash =
        rd_api_core::auth::checked_admin_password(&state.database, &request.password).await?;
    let password_ok = password_hash.is_some();
    // Only the authenticator app gates this path. A passkey is an alternative way in, not an
    // extra step in front of the password — it already carries its own user verification — and
    // counting one here would demand a code from somebody who has no authenticator app at all.
    let second_factor = state.database.list_mfa_credentials().await?;
    let mfa_required = second_factor.iter().any(|credential| {
        credential.kind == rd_core::MfaKind::Totp && credential.confirmed_at.is_some()
    });
    if mfa_required {
        match request
            .code
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        {
            None if password_ok => {
                // Only after the password was right: otherwise this reply would tell an
                // unauthenticated caller that the account exists and uses a second factor.
                return Err(ApiError::unauthorized(
                    "auth.mfa_required",
                    "A code from your authenticator app is required",
                ));
            }
            None => {
                state.access.auth.note_failed_login(client.0).await;
                note_failed_login_audit(&state, client.0, "password").await;
                return Err(crate::error_codes::invalid_credentials());
            }
            Some(code) => {
                // Two steps on purpose. Working out *what* the code is happens whichever half
                // is wrong — it is the secret-store read, the HMAC over the accepted window and
                // the recovery-digest comparison — so a wrong password does not return
                // measurably sooner than a wrong code and the refusal below is the same either
                // way. Only *spending* what was found waits for the password: consuming first
                // let anyone holding a recovery-code printout and no password burn a code
                // permanently on a login that was refused anyway.
                let matched = crate::mfa_handlers::second_factor_match(&state, code).await?;
                let code_ok = password_ok
                    && crate::mfa_handlers::consume_second_factor(&state, matched).await?;
                if !code_ok {
                    state.access.auth.note_failed_login(client.0).await;
                    // Deliberately the same reason either way. The refusal does not tell the
                    // caller which half failed, and neither does the record: an audit log a
                    // caller cannot read is still one an attacker who gains it could.
                    note_failed_login_audit(&state, client.0, "password+totp").await;
                    return Err(crate::error_codes::invalid_credentials());
                }
            }
        }
    } else if !password_ok {
        state.access.auth.note_failed_login(client.0).await;
        note_failed_login_audit(&state, client.0, "password").await;
        return Err(crate::error_codes::invalid_credentials());
    }

    let opened = state
        .access
        .auth
        .open_session(
            &state,
            client.0,
            &headers,
            crate::auth::SignIn {
                password_hash,
                ..crate::auth::SignIn::from_browser(
                    &headers,
                    request.stay_signed_in,
                    rd_core::SignInMethod::Password,
                )
            },
        )
        .await?;
    crate::audit::record(
        &state,
        crate::audit::AuditEvent::success(rd_core::AuditAction::LoginSucceeded)
            .actor(crate::audit::Actor::session(opened.id.to_string()))
            .client(client.0)
            .target("session", opened.id)
            .detail(
                "method",
                if mfa_required {
                    "password+totp"
                } else {
                    "password"
                },
            ),
    )
    .await;
    let mut response = Json(MessageResponse::new("auth.logged_in", "Logged in")).into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, opened.cookie);
    Ok(response)
}

#[utoipa::path(post, path = "/api/v1/capture/pair", tag = "capture", request_body = CapturePairRequest, responses((status = 201, body = CapturePairResponse), (status = 401, description = "The password did not match", body = crate::error::ErrorBody), (status = 403, description = "`auth.confirmation_required`: a signed-in session has to send the password", body = crate::error::ErrorBody)))]
pub async fn pair_capture(
    State(state): State<AppState>,
    client: crate::client::ClientAddress,
    audit: crate::audit::AuditContext,
    granted: Option<Extension<Granted>>,
    Json(request): Json<CapturePairRequest>,
) -> Result<(StatusCode, Json<CapturePairResponse>), ApiError> {
    within_capture_grant(granted.as_ref().map(|Extension(granted)| granted), &request)?;
    crate::step_up::require_new_access(
        &state,
        &audit,
        client.0,
        request.password.as_deref(),
        rd_core::AuditAction::TokenCreated,
    )
    .await?;
    let mut scopes = vec![rd_core::CAPTURE_SCOPE.to_owned()];
    if request.queue_control {
        scopes.push(rd_core::CAPTURE_QUEUE_SCOPE.to_owned());
    }
    if request.server_update {
        scopes.push(rd_core::CAPTURE_SERVER_UPDATE_SCOPE.to_owned());
    }
    let response = crate::api_tokens::pair_with_scopes(
        &state,
        &request.label,
        scopes,
        crate::api_tokens::expiry(request.expires_in_days)?,
        None,
        "capture.label_length",
    )
    .await?;
    // Recorded like an API token (RD-1560-16): a capture token with `capture:server_update` can
    // replace the service, so pairing one is as much a new way in as minting. Never the bearer.
    let mut event = crate::audit::AuditEvent::success(rd_core::AuditAction::TokenCreated)
        .by(&audit)
        .target("token", response.token.id)
        .named(response.token.label.clone())
        .detail("scopes", response.token.scopes.join(" "));
    if let Some(expires_at) = response.token.expires_at {
        event = event.detail("expires_at", expires_at.to_rfc3339());
    }
    crate::audit::record(&state, event).await;
    Ok((StatusCode::CREATED, Json(response)))
}

/// Checks that the caller holds the API area behind each optional capture area it asks for.
///
/// The capture areas sit off the API ladder, so the minting ceiling cannot compare them
/// directly. Each one is matched to the API area that reaches the same service instead:
/// queue control to `api:queue`, server update to `api:admin`. A signed-in session holds
/// every API area and is unaffected; a missing grant covers nothing.
fn within_capture_grant(
    granted: Option<&Granted>,
    request: &CapturePairRequest,
) -> Result<(), ApiError> {
    let holds = |scope| granted.is_some_and(|granted| granted.holds(scope));
    let required = [
        (request.queue_control, rd_core::Scope::Queue),
        (request.server_update, rd_core::Scope::Admin),
    ];
    match required
        .into_iter()
        .find(|(asked, scope)| *asked && !holds(*scope))
    {
        None => Ok(()),
        Some((_, scope)) => Err(ApiError::forbidden(
            "api.scope_exceeds_grant",
            "A token cannot be given an area the credential handing it out does not hold",
        )
        .with_param("scope", scope.as_str())),
    }
}

#[utoipa::path(get, path = "/api/v1/capture/agents", tag = "capture", responses((status = 200, body = [rd_core::CaptureToken])))]
pub async fn list_capture_agents(
    State(state): State<AppState>,
) -> Result<Json<Vec<rd_core::CaptureToken>>, ApiError> {
    Ok(Json(
        state
            .database
            .list_capture_tokens(&[rd_core::CAPTURE_SCOPE])
            .await?,
    ))
}

#[utoipa::path(delete, path = "/api/v1/capture/agents/{id}", tag = "capture", params(("id" = rd_core::CaptureTokenId, Path)), responses((status = 200, body = MessageResponse), (status = 404)))]
pub async fn revoke_capture_agent(
    State(state): State<AppState>,
    audit: crate::audit::AuditContext,
    Path(id): Path<rd_core::CaptureTokenId>,
) -> Result<Json<MessageResponse>, ApiError> {
    // Read before the revocation, which takes the row out of the list (RD-1560-16).
    let label = state
        .database
        .list_capture_tokens(&[rd_core::CAPTURE_SCOPE])
        .await
        .ok()
        .and_then(|tokens| {
            tokens
                .into_iter()
                .find(|token| token.id == id)
                .map(|token| token.label)
        });
    state
        .database
        .revoke_capture_token(id)
        .await
        .map_err(|error| {
            crate::error_codes::store_not_found(
                error,
                "capture.not_found",
                "Capture token not found",
            )
        })?;
    let mut event = crate::audit::AuditEvent::success(rd_core::AuditAction::TokenRevoked)
        .by(&audit)
        .target("token", id);
    if let Some(label) = label {
        event = event.named(label);
    }
    crate::audit::record(&state, event).await;
    Ok(Json(MessageResponse::new(
        "capture.revoked",
        "Capture token revoked",
    )))
}
