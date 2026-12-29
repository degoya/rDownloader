//! The routes outside the session layer: signing in, the first set-up, the providers' redirects back,
//! the health check and the API's own description.

use axum::{
    Router,
    routing::{get, post, put},
};

use crate::{
    AppState, auth_flow_handlers, container_upload, handlers, login_handlers, oidc_handlers,
    passkey_handlers, session_handlers, setup_restore,
};

/// Every route a caller without a credential reaches.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/health", get(handlers::health))
        .route("/api/v1/auth/status", get(login_handlers::auth_status))
        .route("/api/v1/auth/setup", post(login_handlers::setup))
        // The assistant's other way, while nothing is set up (RD-1720-06).
        .route(
            "/api/v1/setup/restore",
            post(setup_restore::open_setup_restore).delete(setup_restore::close_setup_restore),
        )
        .route(
            "/api/v1/setup/restore/upload",
            put(setup_restore::append_setup_restore).layer(container_upload::body_limit(
                setup_restore::CHUNK_BODY_LIMIT_BYTES,
            )),
        )
        .route(
            "/api/v1/setup/restore/preview",
            post(setup_restore::preview_setup_restore),
        )
        .route(
            "/api/v1/setup/restore/start",
            post(setup_restore::start_setup_restore),
        )
        .route("/api/v1/auth/login", post(login_handlers::login))
        .route(
            "/api/v1/auth/passkey/challenge",
            post(passkey_handlers::passkey_challenge),
        )
        .route(
            "/api/v1/auth/passkey/login",
            post(passkey_handlers::passkey_login),
        )
        .route("/api/v1/auth/logout", post(session_handlers::logout))
        // Public so that its refusal is its own: it counts no bearer, and a page of another site is
        // turned away in the handler (RD-1750-05).
        .route(
            "/api/v1/auth/session/renew",
            post(session_handlers::renew_session),
        )
        // Signing in through the identity provider (RD-190-15): two browser navigations, the
        // start and the provider's redirect back. Public like the password sign-in; the
        // callback's credential is its `state` together with the `rd_oidc` binding cookie of the
        // browser that started it (ADR 0021).
        .route(
            "/api/v1/auth/oidc/start",
            get(oidc_handlers::oidc_start).post(oidc_handlers::oidc_start_from_sign_in),
        )
        .route(
            "/api/v1/auth/oidc/callback",
            get(oidc_handlers::oidc_callback),
        )
        // The provider's redirect back from an OAuth sign-in. Public because it arrives from the
        // provider's site, which a `SameSite=Strict` session cookie does not travel from; the
        // `state` it echoes is its credential (`rd_api_core::auth_flow_guard`, security audit
        // 2026-09-30, finding 5).
        .route(
            "/api/v1/oauth/callback",
            get(auth_flow_handlers::oauth_callback),
        )
        .route("/api/v1/openapi.json", get(handlers::openapi))
        // A method these routes do not have answers with the code the protected routes give
        // (RD-1430-04); the router adds `Allow`. After the routes: it applies to those above.
        .method_not_allowed_fallback(|| async { rd_api_core::error_codes::wrong_method() })
        // Nobody signed in reaches these, so nobody may send them the 65 MiB the upload routes
        // need: a sign-in is a few hundred bytes and a passkey assertion a few kilobytes
        // (security audit 2026-09-30, finding 8). Set closer to the handlers than the
        // default below, so it is the one the body extractors read.
        .layer(container_upload::body_limit(
            container_upload::PUBLIC_BODY_LIMIT_BYTES,
        ))
}
