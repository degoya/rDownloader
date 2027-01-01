//! Health, session, capture pairing, packages listing and the event stream.

use axum::{
    Router,
    routing::{delete, get, post},
};
use utoipa::OpenApi;

use crate::{
    AppState, about, about_page, candidate_handlers, capture_agent_handlers, capture_game_mode,
    capture_linkgrabber, capture_queue, capture_server_update, capture_summary, collector_handlers,
    container_upload::upload_limit, data_reset_handlers, handlers, login_handlers, nzb_handlers,
    package_handlers, restart_handlers, settings_handlers, setup_restore, system_cleanup,
    tools_handlers, update_handlers,
};

/// Session-authenticated routes of this area.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/packages", get(package_handlers::list_packages))
        .route("/api/v1/system/media", get(tools_handlers::media_status))
        .route("/api/v1/system/about", get(about_page::system_about))
        .route(
            "/api/v1/system/about/licenses",
            get(about::system_about_licenses),
        )
        .route(
            "/api/v1/system/about/notices",
            get(about::system_about_notices),
        )
        .route(
            "/api/v1/system/data-reset",
            get(data_reset_handlers::data_reset_preview),
        )
        .route(
            "/api/v1/system/cleanup",
            get(system_cleanup::cleanup_preview).post(system_cleanup::run_cleanup),
        )
        .route(
            "/api/v1/system/update",
            get(update_handlers::get_update_status),
        )
        .route(
            "/api/v1/system/update/check",
            post(update_handlers::check_for_updates),
        )
        .route(
            "/api/v1/system/update/download",
            post(update_handlers::download_update),
        )
        .route(
            "/api/v1/system/update/install",
            post(update_handlers::install_update),
        )
        .route(
            "/api/v1/system/update/request",
            post(update_handlers::request_update),
        )
        // A pending restart and "restart now" (RD-1240-32).
        .route(
            "/api/v1/system/restart",
            get(restart_handlers::get_restart_status).post(restart_handlers::restart_service),
        )
        .route(
            "/api/v1/system/tools",
            get(tools_handlers::list_managed_tools),
        )
        .route(
            "/api/v1/system/tools/manifest/refresh",
            post(tools_handlers::refresh_tool_manifest),
        )
        .route(
            "/api/v1/system/tools/{name}/install",
            post(tools_handlers::install_managed_tool),
        )
        .route(
            "/api/v1/system/tools/{name}/activate",
            post(tools_handlers::activate_managed_tool),
        )
        .route(
            "/api/v1/system/tools/{name}/rollback",
            post(tools_handlers::rollback_managed_tool),
        )
        .route(
            "/api/v1/collector/batches",
            get(candidate_handlers::list_batches).post(collector_handlers::collector_intake),
        )
        .route(
            "/api/v1/collector/candidates",
            get(candidate_handlers::list_candidates).delete(candidate_handlers::delete_candidates),
        )
        .route(
            "/api/v1/collector/candidates/{id}",
            get(rd_api_intake::single_reads::get_candidate)
                .delete(candidate_handlers::delete_candidate)
                .patch(collector_handlers::rename_candidate),
        )
        .route(
            "/api/v1/collector/candidates/{id}/enqueue",
            post(candidate_handlers::enqueue_candidate),
        )
        .route(
            "/api/v1/nzb/imports",
            get(nzb_handlers::list_nzb_imports)
                .post(nzb_handlers::import_nzb)
                .layer(upload_limit()),
        )
        .route(
            "/api/v1/nzb/imports/{id}",
            get(rd_api_intake::single_reads::get_nzb_import)
                .delete(nzb_handlers::delete_nzb_import)
                .patch(nzb_handlers::update_nzb_import),
        )
        .route("/api/v1/capture/pair", post(login_handlers::pair_capture))
        .route(
            "/api/v1/capture/agents",
            get(login_handlers::list_capture_agents),
        )
        .route(
            "/api/v1/capture/agents/{id}",
            delete(login_handlers::revoke_capture_agent),
        )
        .route(
            "/api/v1/settings",
            get(settings_handlers::get_settings)
                .put(settings_handlers::put_settings)
                .patch(settings_handlers::patch_settings),
        )
        .route(
            "/api/v1/settings/reset",
            post(settings_handlers::reset_settings),
        )
        .route(
            "/api/v1/settings/capture-agent",
            get(capture_agent_handlers::get_capture_agent_settings)
                .patch(capture_agent_handlers::update_capture_agent_settings),
        )
        .route("/api/v1/events", get(crate::event_stream::events))
}

/// OpenAPI operations of this area.
#[derive(OpenApi)]
#[openapi(paths(
    handlers::health,
    crate::event_stream::events,
    crate::event_stream::capture_events,
    login_handlers::auth_status,
    login_handlers::setup,
    setup_restore::open_setup_restore,
    setup_restore::append_setup_restore,
    setup_restore::preview_setup_restore,
    setup_restore::start_setup_restore,
    setup_restore::close_setup_restore,
    login_handlers::login,
    login_handlers::pair_capture,
    capture_summary::capture_summary,
    capture_queue::pause_capture_queue,
    capture_queue::resume_capture_queue,
    capture_linkgrabber::enqueue_capture_linkgrabber,
    capture_game_mode::hold_capture_game_mode,
    capture_game_mode::release_capture_game_mode,
    capture_game_mode::switch_capture_game_mode,
    capture_server_update::get_capture_server_update,
    capture_server_update::install_capture_server_update,
    capture_server_update::restart_capture_server,
    capture_agent_handlers::read_capture_agent_settings,
    capture_agent_handlers::set_capture_clipboard,
    capture_agent_handlers::report_capture_shortcuts,
    capture_agent_handlers::get_capture_agent_settings,
    capture_agent_handlers::update_capture_agent_settings,
    login_handlers::list_capture_agents,
    login_handlers::revoke_capture_agent,
    package_handlers::list_packages,
    tools_handlers::media_status,
    about_page::system_about,
    about::system_about_licenses,
    about::system_about_notices,
    tools_handlers::list_managed_tools,
    tools_handlers::refresh_tool_manifest,
    tools_handlers::install_managed_tool,
    tools_handlers::activate_managed_tool,
    tools_handlers::rollback_managed_tool,
    update_handlers::get_update_status,
    update_handlers::check_for_updates,
    update_handlers::download_update,
    update_handlers::install_update,
    update_handlers::request_update,
    restart_handlers::get_restart_status,
    restart_handlers::restart_service,
    handlers::capture_ping,
    crate::capture_file::capture_file,
    crate::capture_click_and_load::capture_click_and_load,
    candidate_handlers::list_batches,
    candidate_handlers::list_candidates,
    candidate_handlers::delete_candidate,
    candidate_handlers::delete_candidates,
    candidate_handlers::enqueue_candidate,
    nzb_handlers::list_nzb_imports,
    nzb_handlers::import_nzb,
    nzb_handlers::capture_nzb,
    nzb_handlers::update_nzb_import,
    nzb_handlers::delete_nzb_import,
    settings_handlers::get_settings,
    settings_handlers::put_settings,
    settings_handlers::patch_settings,
    settings_handlers::reset_settings,
    data_reset_handlers::data_reset_preview,
    system_cleanup::cleanup_preview,
    system_cleanup::run_cleanup,
    rd_api_intake::single_reads::get_candidate,
    rd_api_intake::single_reads::get_nzb_import,
))]
pub(crate) struct Doc;
