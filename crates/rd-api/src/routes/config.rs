//! Categories, storage roots, hotfolders, accounts, proxies, settings and setup routes.

use axum::{
    Router,
    routing::{get, post},
};
use rd_api_admin::category_import;
use rd_api_core::import_upload::IMPORT_BODY_LIMIT_BYTES;
use utoipa::OpenApi;

use rd_api_admin::account_import;

use crate::{
    AppState, auth_flow_handlers, backup_destination_handlers, backup_handlers,
    browser_session_handlers, config_handlers,
    container_upload::{self, body_limit, upload_limit},
    hosters, providers_handlers, regex_tester, remote_job_handlers, routing_backup,
    settings_backup, setup_handlers, storage_capacity,
};

/// Session-authenticated routes of this area.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .merge(configuration_routes())
        .merge(remote_job_routes())
        .merge(setup_and_backup_routes())
}

/// Categories, storage roots, hotfolders, accounts, proxies and the provider sign-in.
fn configuration_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/accounts/{id}/hosters",
            get(hosters::list_account_hosters),
        )
        .route(
            "/api/v1/storage-roots",
            get(config_handlers::list_storage_roots).post(config_handlers::create_storage_root),
        )
        .route(
            "/api/v1/categories",
            get(config_handlers::list_categories).post(config_handlers::create_category),
        )
        .route(
            "/api/v1/category-rules",
            get(config_handlers::list_category_rules).post(config_handlers::create_category_rule),
        )
        .route(
            "/api/v1/hotfolders",
            get(config_handlers::list_hotfolders).post(config_handlers::create_hotfolder),
        )
        .route(
            "/api/v1/storage-roots/{id}",
            get(rd_api_admin::single_reads::get_storage_root)
                .put(config_handlers::update_storage_root)
                .delete(config_handlers::delete_storage_root),
        )
        .route(
            "/api/v1/categories/{id}",
            get(rd_api_admin::single_reads::get_category)
                .put(config_handlers::update_category)
                .delete(config_handlers::delete_category),
        )
        .route(
            "/api/v1/categories/{id}/download-window",
            axum::routing::put(config_handlers::set_category_download_window),
        )
        .route(
            "/api/v1/categories/{id}/default-priority",
            axum::routing::put(config_handlers::set_category_default_priority),
        )
        // RD-1590-04: categories taken over from a SABnzbd or NZBGet configuration, in two
        // steps, with the server import's body limit.
        .route(
            "/api/v1/category-import/preview",
            post(category_import::preview_category_import)
                .layer(body_limit(IMPORT_BODY_LIMIT_BYTES)),
        )
        .route(
            "/api/v1/category-import",
            post(category_import::import_categories).layer(body_limit(IMPORT_BODY_LIMIT_BYTES)),
        )
        .route(
            "/api/v1/category-rules/{id}",
            get(rd_api_admin::single_reads::get_category_rule)
                .put(config_handlers::update_category_rule)
                .delete(config_handlers::delete_category_rule),
        )
        .route(
            "/api/v1/category-rules/test-regex",
            axum::routing::post(regex_tester::test_category_rule_regex),
        )
        .route(
            "/api/v1/hotfolders/example",
            get(config_handlers::hotfolder_example),
        )
        .route(
            "/api/v1/hotfolders/{id}",
            get(rd_api_admin::single_reads::get_hotfolder)
                .put(config_handlers::update_hotfolder)
                .delete(config_handlers::delete_hotfolder),
        )
        .route(
            "/api/v1/accounts",
            get(config_handlers::list_accounts)
                .post(config_handlers::create_account)
                .layer(cookie_set_limit()),
        )
        .route(
            "/api/v1/accounts/order",
            axum::routing::put(config_handlers::set_account_order),
        )
        // Accounts from another program's account file (RD-1590-01): a preview, then the
        // take-over with the same file again. Static segments beside `{id}`, like `order`.
        .route(
            "/api/v1/accounts/import/preview",
            post(account_import::preview_account_import).layer(upload_limit()),
        )
        .route(
            "/api/v1/accounts/import",
            post(account_import::import_accounts).layer(upload_limit()),
        )
        .route(
            "/api/v1/accounts/{id}",
            get(rd_api_admin::single_reads::get_account)
                .put(config_handlers::update_account)
                .delete(config_handlers::delete_account)
                .layer(cookie_set_limit()),
        )
        .route(
            "/api/v1/accounts/{id}/test",
            post(config_handlers::test_account),
        )
        .route(
            "/api/v1/accounts/{id}/browser-session",
            get(browser_session_handlers::get_browser_session)
                .post(browser_session_handlers::begin_browser_session)
                .delete(browser_session_handlers::cancel_browser_session),
        )
        .route(
            "/api/v1/proxy-profiles",
            get(config_handlers::list_proxy_profiles).post(config_handlers::create_proxy_profile),
        )
        .route(
            "/api/v1/proxy-profiles/{id}",
            get(rd_api_admin::single_reads::get_proxy_profile)
                .put(config_handlers::update_proxy_profile)
                .delete(config_handlers::delete_proxy_profile),
        )
        .route(
            "/api/v1/accounts/{id}/auth/begin",
            post(auth_flow_handlers::begin_auth),
        )
        .route(
            "/api/v1/accounts/{id}/auth",
            get(auth_flow_handlers::get_auth).delete(auth_flow_handlers::cancel_auth),
        )
}

/// An account carries a cookie set of up to 4 MiB: its own limit, past the default (RD-1560-09).
fn cookie_set_limit() -> tower::layer::util::Stack<
    axum::Extension<container_upload::BodyLimit>,
    axum::extract::DefaultBodyLimit,
> {
    container_upload::body_limit(container_upload::COOKIE_SET_BODY_LIMIT_BYTES)
}

/// Remote jobs and the provider table.
fn remote_job_routes() -> Router<AppState> {
    Router::new()
        // Jobs that run at a provider (RD-108-04). Deleting at the provider and removing the
        // row from this list are separate paths on purpose: the first is a POST that has to
        // carry a confirmation, the second a plain DELETE that sends nothing anywhere.
        .route(
            "/api/v1/remote-jobs",
            get(remote_job_handlers::list_remote_jobs),
        )
        // Which providers can take a job at all, read from the installed manifests. A static
        // segment beside `{id}`: `providers` is not a job identifier and never will be.
        .route(
            "/api/v1/remote-jobs/providers",
            get(remote_job_handlers::list_remote_job_providers),
        )
        // The whole (filtered) list at once (RD-1200-01): a static segment beside `{id}`,
        // like `providers`, and a POST because it carries the filter and the confirmation.
        .route(
            "/api/v1/remote-jobs/clear",
            post(remote_job_handlers::clear_remote_jobs),
        )
        .route(
            "/api/v1/remote-jobs/{id}",
            axum::routing::delete(remote_job_handlers::forget_remote_job),
        )
        .route(
            "/api/v1/remote-jobs/{id}/choice",
            post(remote_job_handlers::choose_remote_job_entries),
        )
        .route(
            "/api/v1/remote-jobs/{id}/discard",
            post(remote_job_handlers::discard_remote_job),
        )
        .route(
            "/api/v1/accounts/{id}/remote-jobs",
            post(remote_job_handlers::submit_remote_job).layer(upload_limit()),
        )
        .route("/api/v1/providers", get(providers_handlers::list_providers))
        .route("/api/v1/setup/status", get(setup_handlers::setup_status))
        .route(
            "/api/v1/setup/complete",
            post(setup_handlers::complete_setup),
        )
}

/// Setup, storage capacity, routing and settings transfer, and backups.
fn setup_and_backup_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/storage/capacity",
            get(storage_capacity::storage_capacity),
        )
        .route(
            "/api/v1/storage/capacity/{target}/resume",
            post(storage_capacity::resume_storage),
        )
        .route(
            "/api/v1/routing/export",
            get(routing_backup::export_routing),
        )
        .route(
            "/api/v1/routing/import",
            post(routing_backup::import_routing).layer(upload_limit()),
        )
        .route(
            "/api/v1/settings/export",
            post(settings_backup::export_settings),
        )
        .route(
            "/api/v1/settings/import",
            post(settings_backup::import_settings).layer(upload_limit()),
        )
        .route(
            "/api/v1/settings/import/preview",
            post(settings_backup::preview_settings_import).layer(upload_limit()),
        )
        .route(
            "/api/v1/backups",
            get(backup_handlers::get_backup_config).put(backup_handlers::update_backup_config),
        )
        .route(
            "/api/v1/backups/passphrase",
            axum::routing::put(backup_handlers::set_backup_passphrase),
        )
        .route(
            "/api/v1/backups/runs",
            get(backup_handlers::list_backup_runs).post(backup_handlers::run_backup),
        )
        .route(
            "/api/v1/backups/runs/clear",
            post(crate::data_reset_handlers::clear_backup_history),
        )
        .route(
            "/api/v1/backups/destinations",
            post(backup_destination_handlers::create_backup_destination),
        )
        .route(
            "/api/v1/backups/destinations/{id}",
            get(rd_api_admin::single_reads::get_backup_destination)
                .put(backup_destination_handlers::update_backup_destination)
                .delete(backup_destination_handlers::delete_backup_destination),
        )
        .route(
            "/api/v1/backups/destinations/{id}/retention",
            get(backup_destination_handlers::preview_backup_retention),
        )
        .route(
            "/api/v1/backups/archives",
            get(backup_destination_handlers::list_backup_archives),
        )
        .route(
            "/api/v1/backups/archives/{id}/verify",
            post(backup_destination_handlers::verify_backup_archive),
        )
        .route(
            "/api/v1/backups/verifications",
            get(backup_destination_handlers::list_backup_verifications),
        )
}

/// OpenAPI operations of this area.
#[derive(OpenApi)]
#[openapi(paths(
    setup_handlers::setup_status,
    setup_handlers::complete_setup,
    settings_backup::export_settings,
    settings_backup::import_settings,
    settings_backup::preview_settings_import,
    backup_handlers::get_backup_config,
    backup_handlers::update_backup_config,
    backup_handlers::set_backup_passphrase,
    backup_handlers::run_backup,
    backup_handlers::list_backup_runs,
    crate::data_reset_handlers::clear_backup_history,
    backup_destination_handlers::create_backup_destination,
    backup_destination_handlers::update_backup_destination,
    backup_destination_handlers::delete_backup_destination,
    backup_destination_handlers::preview_backup_retention,
    backup_destination_handlers::list_backup_archives,
    backup_destination_handlers::verify_backup_archive,
    backup_destination_handlers::list_backup_verifications,
    routing_backup::export_routing,
    routing_backup::import_routing,
    storage_capacity::storage_capacity,
    storage_capacity::resume_storage,
    config_handlers::list_storage_roots,
    config_handlers::create_storage_root,
    config_handlers::update_storage_root,
    config_handlers::delete_storage_root,
    config_handlers::list_categories,
    config_handlers::create_category,
    config_handlers::update_category,
    config_handlers::delete_category,
    config_handlers::set_category_download_window,
    config_handlers::set_category_default_priority,
    category_import::preview_category_import,
    category_import::import_categories,
    config_handlers::list_category_rules,
    config_handlers::create_category_rule,
    config_handlers::update_category_rule,
    config_handlers::delete_category_rule,
    regex_tester::test_category_rule_regex,
    config_handlers::list_hotfolders,
    config_handlers::hotfolder_example,
    config_handlers::create_hotfolder,
    config_handlers::update_hotfolder,
    config_handlers::delete_hotfolder,
    config_handlers::list_accounts,
    config_handlers::create_account,
    config_handlers::set_account_order,
    config_handlers::update_account,
    config_handlers::delete_account,
    config_handlers::test_account,
    account_import::preview_account_import,
    account_import::import_accounts,
    browser_session_handlers::begin_browser_session,
    browser_session_handlers::get_browser_session,
    browser_session_handlers::cancel_browser_session,
    // Registered in the capture router (see `crate::router`), documented here beside the
    // account half of the same handover (RD-120-45).
    browser_session_handlers::list_capture_browser_sessions,
    browser_session_handlers::deliver_capture_browser_session,
    browser_session_handlers::decline_capture_browser_session,
    hosters::list_account_hosters,
    config_handlers::list_proxy_profiles,
    config_handlers::create_proxy_profile,
    config_handlers::update_proxy_profile,
    config_handlers::delete_proxy_profile,
    auth_flow_handlers::begin_auth,
    auth_flow_handlers::get_auth,
    auth_flow_handlers::cancel_auth,
    auth_flow_handlers::oauth_callback,
    providers_handlers::list_providers,
    remote_job_handlers::list_remote_jobs,
    remote_job_handlers::list_remote_job_providers,
    remote_job_handlers::submit_remote_job,
    remote_job_handlers::choose_remote_job_entries,
    remote_job_handlers::discard_remote_job,
    remote_job_handlers::forget_remote_job,
    remote_job_handlers::clear_remote_jobs,
    rd_api_admin::single_reads::get_account,
    rd_api_admin::single_reads::get_backup_destination,
    rd_api_admin::single_reads::get_category,
    rd_api_admin::single_reads::get_category_rule,
    rd_api_admin::single_reads::get_hotfolder,
    rd_api_admin::single_reads::get_proxy_profile,
    rd_api_admin::single_reads::get_storage_root,
))]
pub(crate) struct Doc;
