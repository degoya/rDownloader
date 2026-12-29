//! Axum REST, SSE, authentication and embedded web assets.
//!
//! The assembly (RD-160-06): the router, the OpenAPI document, the event stream, the web assets and
//! the About page's licence list. The handlers live in the crates below — `rd-api-core`,
//! `rd-api-access`, `rd-api-intake`, `rd-api-queue`, `rd-api-admin`, `rd-api-compat` and
//! `rd-api-mcp` — so rustc compiles the areas side by side and a change rebuilds its area and
//! what assembles it, not the whole surface.

#![warn(unreachable_pub)]

mod about;
mod conditional;
mod created_location;
#[cfg(test)]
mod download_address_rule_tests;
mod event_stream;
mod handlers;
#[cfg(test)]
mod mcp_coverage;
#[cfg(test)]
mod mcp_handler_tests;
#[cfg(test)]
mod mcp_untrusted_tests;
mod openapi;
#[cfg(test)]
mod paging_bounds_tests;
mod request_span;
mod routes;
#[cfg(test)]
mod scope_policy_tests;
mod security_headers;
mod static_assets;
mod stream_standing;
mod trace_context;
#[cfg(test)]
mod untested_routes_tests;

use std::net::SocketAddr;

use anyhow::Result;
use axum::{
    Router, middleware,
    routing::{get, post, put},
};
use tower_http::{cors::CorsLayer, limit::RequestBodyLimitLayer, trace::TraceLayer};

pub use rd_api_admin::{
    backup_service, diagnostics_checks, plugin_repository_handlers::prepare_plugin_repositories,
    plugin_update_policy::VersionChoicePolicy, restart_auto, restart_service, system_cleanup,
    update_auto_install,
};
pub use rd_api_core::{
    AccessState, AdminState, ApiError, AppState, AppStateBuilder, AuthService, BuildInfo,
    HotFolderService, IntakeState, LinkCheckService, QueueState, RUNTIME_FIELDS, RefusedSetting,
    RemoteJobChoiceOutcome, RemoteJobDiscardOutcome, RemoteJobRefused, RemoteJobService,
    RemoteJobSubmitOutcome, RemoteServices, RuntimeState, audit, background, diagnosed_settings,
    dto::SettingsResponse, local_control, notify_notice, oidc_client, password_reset, policy_rows,
    required_scope, runtime_settings, service_switches, startup_settings,
};
pub use rd_api_intake::{site_rules_service, site_rules_service::catalogue as site_rule_catalogue};

// The modules of the crates below, at this crate's root, so that a module here names them as
// `crate::…` exactly as it did while the HTTP surface was one crate (RD-160-06).
use rd_api_access::{
    api_tokens, audit_handlers, auth_flow_handlers, auth_profile_handlers,
    browser_session_handlers, login_handlers, mfa_handlers, oidc_handlers, oidc_settings_handlers,
    passkey_handlers, password_handlers, password_login_handlers, password_reset_handlers,
    session_handlers, setup_handlers,
};
use rd_api_admin::{
    about_page, automation_handlers, backup_destination_handlers, backup_handlers,
    capture_agent_handlers, capture_game_mode, capture_server_update, config_handlers,
    data_reset_handlers, diagnostics_dto, diagnostics_handlers, lifecycle_handlers,
    log_export_handlers, log_level_handlers, notify_handlers, object_storage_handlers,
    plugin_bundled, plugin_handlers, plugin_lifecycle, plugin_repository_handlers,
    plugin_update_policy, providers_handlers, remote_handlers, restart_handlers, restore_handlers,
    restore_uploads, routing_backup, settings_backup, settings_backup_crypto, settings_backup_dto,
    settings_handlers, setup_restore, stats_handlers, stats_retention_service, tools_handlers,
    update_handlers, web_push_handlers,
};
use rd_api_compat as compat;
use rd_api_core::{
    auth, automation_input, automation_service, client, container_upload, dto, error, hosters,
    postprocess_handlers, reconnect_service, storage_capacity,
};
use rd_api_intake::{
    area_backup, candidate_handlers, captcha_handlers, capture_click_and_load, capture_file,
    capture_linkgrabber, collector_handlers, container_handlers, indexer_handlers, indexer_search,
    link_filter_handlers, nzb_handlers, regex_tester, remote_listing_handlers, site_rule_picks,
    site_rules_dto, site_rules_handlers, stream_handlers, stream_schedule_handlers,
    subscription_autoqueue, subscription_handlers, torrent_import,
};
use rd_api_mcp as mcp;
use rd_api_queue::{
    auto_remove_service, bandwidth_handlers, bandwidth_manual_handlers, capture_queue,
    capture_summary, collision_handlers, download_handlers, download_sources, duplicates,
    media_dto, media_handlers, metrics, nzb_remote_job_handlers, package_clear, package_export,
    package_handlers, power_handlers, queue_pause_handlers, queue_search, reconnect_handlers,
    remote_job_handlers, replay_dto, replay_handlers, stop_mark_handlers, storage_handlers,
    torrent_control, torrent_handlers, torrent_trackers, usenet_handlers,
};

pub use rd_api_core::container_upload::PUBLIC_BODY_LIMIT_BYTES;

/// OpenAPI document generated from the Rust handler contracts.
/// Builds the complete same-origin API and SPA router.
pub fn router(state: AppState) -> Router {
    // Completes the AutoQueue path: a subscription's links are promoted into the download
    // queue once their online check finishes. Started here so it exists for every way the
    // application is assembled, tests included.
    subscription_autoqueue::start(state.clone());
    // The same for the containers of a watched folder that starts them (#66).
    rd_api_intake::hotfolder_autostart::start(state.clone());
    // Removes finished packages on a delay, for the same reason and in the same place.
    auto_remove_service::start(state.clone());
    // Watches for free downloads stuck behind an address limit.
    state.queue.reconnect.clone().start(state.clone());
    // Thins the persistent transfer statistics, and dates the uptime metric (RD-110-01).
    stats_retention_service::start(state.clone());
    // Runs the scheduled full backup, after marking a run the last stop interrupted (RD-160-01).
    backup_service::start(state.clone());
    metrics::mark_started();

    let public = Router::new()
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
        // Signing in through the identity provider (RD-190-15): two browser navigations, the
        // start and the provider's redirect back. Public like the password sign-in; the
        // callback's credential is its `state` together with the `rd_oidc` binding cookie of the
        // browser that started it (ADR 0021).
        .route("/api/v1/auth/oidc/start", get(oidc_handlers::oidc_start))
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
        .layer(container_upload::body_limit(PUBLIC_BODY_LIMIT_BYTES));

    let protected = routes::protected()
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            created_location::add,
        ))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_session,
        ));

    // Capture routes are token-authenticated and reachable from browser extensions,
    // userscripts and other tools: allow cross-origin calls (bearer header, JSON body).
    let capture_cors = CorsLayer::new()
        .allow_origin(tower_http::cors::Any)
        .allow_methods([
            axum::http::Method::GET,
            axum::http::Method::POST,
            axum::http::Method::OPTIONS,
        ])
        .allow_headers([
            axum::http::header::AUTHORIZATION,
            axum::http::header::CONTENT_TYPE,
        ]);
    let capture = Router::new()
        // A batch of links each with its request body: its own limit, past the default.
        .route(
            "/api/v1/capture/batches",
            post(collector_handlers::capture_intake).layer(container_upload::body_limit(
                container_upload::CAPTURE_BATCH_BODY_LIMIT_BYTES,
            )),
        )
        .route(
            "/api/v1/capture/cookies",
            post(auth_profile_handlers::capture_cookies),
        )
        .route(
            "/api/v1/capture/captchas",
            get(captcha_handlers::list_capture_captchas),
        )
        .route(
            "/api/v1/capture/captchas/{id}/token",
            post(captcha_handlers::answer_capture_captcha),
        )
        .route(
            "/api/v1/capture/captchas/{id}/skip",
            post(captcha_handlers::skip_capture_captcha),
        )
        .route(
            "/api/v1/capture/captchas/{id}/no-widget",
            post(captcha_handlers::report_capture_captcha_without_widget),
        )
        .route(
            "/api/v1/capture/browser-sessions",
            get(browser_session_handlers::list_capture_browser_sessions),
        )
        .route(
            "/api/v1/capture/browser-sessions/{id}",
            post(browser_session_handlers::deliver_capture_browser_session).layer(
                container_upload::body_limit(container_upload::COOKIE_SET_BODY_LIMIT_BYTES),
            ),
        )
        .route(
            "/api/v1/capture/browser-sessions/{id}/decline",
            post(browser_session_handlers::decline_capture_browser_session),
        )
        .route(
            "/api/v1/capture/file",
            post(capture_file::capture_file).layer(container_upload::upload_limit()),
        )
        // Click'n'Load the browser extension took in place of the agent (RD-1260-10): `jk` is
        // evaluated here, in the agent's sandbox, never in the browser. Its limit sits closer to
        // the handler than the default one, so it is the one the JSON extractor reads.
        .route(
            "/api/v1/capture/click-and-load",
            post(capture_click_and_load::capture_click_and_load).layer(
                container_upload::body_limit(capture_click_and_load::BODY_LIMIT_BYTES),
            ),
        )
        .route(
            "/api/v1/capture/nzb",
            post(nzb_handlers::capture_nzb).layer(container_upload::upload_limit()),
        )
        .route("/api/v1/capture/ping", get(handlers::capture_ping))
        .route("/api/v1/capture/events", get(event_stream::capture_events))
        // What the agent is set to from the service (RD-1180-01, RD-1180-03): it reads this (with
        // a tray, the summary below carries it, RD-1560-23), switches the clipboard pause from
        // its tray and reports its shortcut registrations.
        .route(
            "/api/v1/capture/agent-settings",
            get(capture_agent_handlers::read_capture_agent_settings),
        )
        .route(
            "/api/v1/capture/clipboard",
            post(capture_agent_handlers::set_capture_clipboard),
        )
        .route(
            "/api/v1/capture/shortcut-report",
            post(capture_agent_handlers::report_capture_shortcuts),
        )
        .route(
            "/api/v1/capture/summary",
            get(capture_summary::capture_summary),
        )
        // The tray's "pause all" and "resume all" (RD-1100-06): inside `require_capture`, and
        // only for a token paired with queue control on top of that.
        .route(
            "/api/v1/capture/queue/pause",
            post(capture_queue::pause_capture_queue).route_layer(middleware::from_fn_with_state(
                rd_core::Scope::CaptureQueue,
                auth::require_capture_scope,
            )),
        )
        .route(
            "/api/v1/capture/queue/resume",
            post(capture_queue::resume_capture_queue).route_layer(middleware::from_fn_with_state(
                rd_core::Scope::CaptureQueue,
                auth::require_capture_scope,
            )),
        )
        // The agent's game mode (RD-1240-19), behind the same right: it pauses the queue too.
        // The tray's switch of it (RD-1240-23) as well.
        .route(
            "/api/v1/capture/game-mode",
            post(capture_game_mode::switch_capture_game_mode).route_layer(
                middleware::from_fn_with_state(
                    rd_core::Scope::CaptureQueue,
                    auth::require_capture_scope,
                ),
            ),
        )
        .route(
            "/api/v1/capture/game-mode/hold",
            post(capture_game_mode::hold_capture_game_mode).route_layer(
                middleware::from_fn_with_state(
                    rd_core::Scope::CaptureQueue,
                    auth::require_capture_scope,
                ),
            ),
        )
        .route(
            "/api/v1/capture/game-mode/release",
            post(capture_game_mode::release_capture_game_mode).route_layer(
                middleware::from_fn_with_state(
                    rd_core::Scope::CaptureQueue,
                    auth::require_capture_scope,
                ),
            ),
        )
        // The service's update in the tray (RD-1240-25): every agent reads whether there is one;
        // installing it takes a right of its own, not queue control.
        .route(
            "/api/v1/capture/server-update",
            get(capture_server_update::get_capture_server_update),
        )
        .route(
            "/api/v1/capture/server-update/install",
            post(capture_server_update::install_capture_server_update).route_layer(
                middleware::from_fn_with_state(
                    rd_core::Scope::CaptureServerUpdate,
                    auth::require_capture_scope,
                ),
            ),
        )
        // Restarting the service from the tray for what waits for the next start (RD-1240-32),
        // behind the same right as installing its update.
        .route(
            "/api/v1/capture/server-update/restart",
            post(capture_server_update::restart_capture_server).route_layer(
                middleware::from_fn_with_state(
                    rd_core::Scope::CaptureServerUpdate,
                    auth::require_capture_scope,
                ),
            ),
        )
        // The tray's "Add all from LinkGrabber" (RD-1240-07), behind the same right.
        .route(
            "/api/v1/capture/linkgrabber/enqueue",
            post(capture_linkgrabber::enqueue_capture_linkgrabber).route_layer(
                middleware::from_fn_with_state(
                    rd_core::Scope::CaptureQueue,
                    auth::require_capture_scope,
                ),
            ),
        )
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_capture,
        ))
        .layer(capture_cors);

    // MCP endpoint: one path serves POST (JSON-RPC), GET (SSE) and DELETE (session end).
    // No CORS on purpose — MCP clients are non-browser processes with a bearer token.
    let mcp_routes = Router::new()
        .route_service("/mcp", mcp::service(state.clone()))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_api_token,
        ));

    let application = public
        .merge(protected)
        .merge(capture)
        .merge(mcp_routes)
        .merge(compat::routes(&state))
        .fallback(static_assets::serve)
        // What every body extractor reads unless its route says otherwise (RD-1560-09): the
        // upload routes carry `upload_limit` and the public ones their own, both closer to the
        // handler, so they win. The transport's ceiling below is the upload routes' limit.
        .layer(container_upload::body_limit(
            container_upload::DEFAULT_BODY_LIMIT_BYTES,
        ))
        .layer(RequestBodyLimitLayer::new(
            container_upload::BODY_LIMIT_BYTES,
        ))
        // Outside the limit layer, so the bare 413 it answers a JSON request with gets a code.
        .layer(middleware::from_fn(container_upload::code_oversized_json))
        .layer(TraceLayer::new_for_http().make_span_with(request_span::request_span))
        // Establishes the trace every request belongs to (RD-110-03). Inside the HTTP
        // trace layer, so the span it opens is the parent of everything the handler does.
        .layer(middleware::from_fn(trace_context::attach))
        .with_state(state.clone());

    // The mount point has to be gone *before* anything routes on the path, and
    // `Router::layer` cannot do that: it wraps each route, so routing has already happened by
    // the time it runs. Wrapping the finished router as a service is what puts the middleware
    // in front of the routing instead of behind it.
    //
    // Doing it this way rather than nesting the routes under the base keeps every route
    // pattern — and therefore every `MatchedPath`, and therefore the whole scope policy —
    // written as `/api/v1/…` no matter where the service is mounted.
    //
    // The host check goes in front of everything, the mount point included: a request under a
    // name this service does not answer to is refused whatever path it asks for, the web
    // interface's own files among them (security review 2026-09-28, finding 3).
    //
    // The security headers wrap even that, so the refusal carries them too (audit 2026-10-05, S5).
    Router::new().fallback_service(
        tower::ServiceBuilder::new()
            .layer(middleware::map_response(security_headers::add))
            .layer(middleware::from_fn_with_state(
                state.clone(),
                rd_api_core::host_check::require_known_host,
            ))
            .layer(middleware::from_fn_with_state(
                state,
                client::strip_base_path,
            ))
            .service(application),
    )
}

/// How long the open connections have to finish once the service stops.
///
/// The graceful stop waits for every response that is still being sent. The event streams end
/// with the stop themselves, and the MCP sessions with them; this bounds everything else --
/// a large file being served, a client that stopped reading -- so the stop never waits on a
/// peer. A cut-off response is what a client sees of a service that went away anyway.
pub const CONNECTION_DRAIN: std::time::Duration = std::time::Duration::from_secs(10);

/// Runs the service on a bound `listener` until `state.runtime.shutdown` is cancelled -- by a signal,
/// by `POST /api/v1/system/shutdown`, or by the updater through that route (RD-180-02).
///
/// Returns once every connection ended, or [`CONNECTION_DRAIN`] after the stop at the latest.
pub async fn serve_on(state: AppState, listener: tokio::net::TcpListener) -> Result<()> {
    state.access.auth.load(&state).await?;
    rd_api_core::host_check::load(&state).await;
    if state.access.auth.disabled() {
        tracing::warn!(
            "administrator login is disabled in the settings; every client on this machine is \
             trusted, every other one has to sign in"
        );
    }
    let bound = listener.local_addr()?;
    tracing::info!(address = %bound, "rDownloader listening");
    let shutdown = state.runtime.shutdown.clone();
    // With connect info, so a handler can see who is actually calling. Without it the peer
    // address is unreachable anywhere in the application, which makes both rate limiting and
    // the session inventory impossible to do honestly — the first would have nothing to key
    // on and the second nothing to show. The bound address beside it tells a peer on this
    // machine's own interface address from another machine (`client::from_this_machine`).
    let server = axum::serve(
        listener,
        router(state)
            .layer(axum::Extension(rd_api_core::client::ListenAddress(bound)))
            .into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown.clone().cancelled_owned());
    let drained = async {
        shutdown.cancelled().await;
        tokio::time::sleep(CONNECTION_DRAIN).await;
    };
    tokio::select! {
        result = std::future::IntoFuture::into_future(server) => result?,
        () = drained => tracing::warn!(
            seconds = CONNECTION_DRAIN.as_secs(),
            "connections were still open after the stop; the service ends without them"
        ),
    }
    Ok(())
}

/// Returns the generated OpenAPI document.
///
/// # Errors
///
/// When the system starts no thread to build it on.
pub fn openapi_document() -> std::io::Result<utoipa::openapi::OpenApi> {
    let mut document = openapi::document()?;
    created_location::declare(&mut document);
    Ok(document)
}
