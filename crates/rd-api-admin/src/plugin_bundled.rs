//! The bundled plugins by service: what is installed, what is available, and installing a
//! service from the bundle (RD-160-05).
//!
//! A start installs only what the person chose: newer versions of the installed plugins, and on
//! a fresh installation's first start the services that need no account. Everything else in the
//! bundle stays available here — for the setup wizard's "Your services" step and the plugin
//! manager — and installing it takes one request, with no upload and no key to confirm: the
//! packages are the release's own, verified again from the bundle directory as they install.
//! Removing a service takes one request too (RD-180-14), and no later start brings it back:
//! only a fresh installation's first start installs anything new.
//!
//! Since RD-1260-02 the repository comes first: a service installs each plugin from the
//! repository when one offers the bundle's version or a newer one of the same plugin — signed by
//! the same key, asking for nothing more — and its host answers, and from the bundle only
//! otherwise, so a machine without a network still gets every service the release ships. The
//! catalogue is the plugin manager's one view of the plugins: the bundle's services and what only
//! a repository offers, each plugin with its origin and its waiting update.

use std::collections::{HashMap, HashSet};

use axum::extract::State;
use rd_api_core::extract::{Json, Query};
use rd_core::PluginId;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::{ApiError, AppState, dto::MessageResponse};

mod catalogue;
mod dto;

use catalogue::RepositoryView;
pub use dto::*;

/// At most this many services in one install or remove request; the bundle has far fewer.
const MAX_SERVICES_PER_REQUEST: usize = 256;

/// The newest installed version of every installed plugin.
async fn installed_versions(state: &AppState) -> Result<HashMap<PluginId, String>, ApiError> {
    let mut versions: HashMap<PluginId, Vec<String>> = HashMap::new();
    for manifest in state.admin.plugins.list_installed().await? {
        versions
            .entry(manifest.id)
            .or_default()
            .push(manifest.version);
    }
    Ok(versions
        .into_iter()
        .filter_map(|(id, versions)| {
            let loaded: Vec<&str> = versions.iter().map(String::as_str).collect();
            rd_plugin_host::default_version(&loaded, None).map(|newest| (id, newest.to_owned()))
        })
        .collect())
}

/// `de-DE` and `de` both read the German texts.
fn language(locale: Option<&str>) -> String {
    locale
        .and_then(|value| value.split(['-', '_']).next())
        .map(str::to_ascii_lowercase)
        .filter(|value| rd_plugin_host::valid_language(value))
        .unwrap_or_else(|| "en".to_owned())
}

fn service_response(
    service: &rd_plugin_host::BundledService,
    installed: &HashMap<PluginId, String>,
    language: &str,
    view: &RepositoryView,
) -> BundledServiceResponse {
    let plugins: Vec<BundledPluginResponse> = service
        .packages
        .iter()
        .map(|package| view.plugin(package, installed.get(&package.manifest.id), language))
        .collect();
    let present = plugins
        .iter()
        .filter(|plugin| plugin.installed_version.is_some())
        .count();
    let primary = service.primary();
    BundledServiceResponse {
        key: service.key.clone(),
        name: primary.name(language).to_owned(),
        description: primary.description(language).to_owned(),
        category: service.category.as_str().to_owned(),
        needs_account: service.needs_account,
        provider: primary
            .manifest
            .provider
            .as_ref()
            .map(|provider| provider.slug.clone()),
        state: if present == plugins.len() {
            BundledServiceState::Installed
        } else if present == 0 {
            BundledServiceState::Available
        } else {
            BundledServiceState::Partial
        },
        update_available: plugins.iter().any(|plugin| plugin.update.is_some()),
        plugins,
    }
}

/// The bundle by service, with what of it is installed, where each plugin installs from and the
/// update waiting for it, and what only the repositories offer (RD-1260-02).
#[utoipa::path(
    get,
    path = "/api/v1/plugins/bundled",
    tag = "plugins",
    params(BundledCatalogueQuery),
    responses((status = 200, body = BundledCatalogueResponse))
)]
pub async fn list_bundled_services(
    State(state): State<AppState>,
    Query(query): Query<BundledCatalogueQuery>,
) -> Result<Json<BundledCatalogueResponse>, ApiError> {
    let language = language(query.locale.as_deref());
    let installed = installed_versions(&state).await?;
    let view = RepositoryView::read(&state).await;
    let catalogue = state.admin.plugins.bundled_services();
    let services = catalogue
        .iter()
        .map(|service| service_response(service, &installed, &language, &view))
        .collect();
    let repository_services = view.repository_services(&catalogue, &installed);
    Ok(Json(BundledCatalogueResponse {
        services,
        repository_services,
    }))
}

/// The named services, every one looked up before anything changes, so a request naming an
/// unknown one changes nothing.
fn chosen_services<'a>(
    catalogue: &'a [rd_plugin_host::BundledService],
    keys: &[String],
) -> Result<Vec<&'a rd_plugin_host::BundledService>, ApiError> {
    if keys.is_empty() || keys.len() > MAX_SERVICES_PER_REQUEST {
        return Err(ApiError::bad_request(
            "plugin.bundled_services_invalid",
            format!("Name between 1 and {MAX_SERVICES_PER_REQUEST} services"),
        )
        .with_param("max", MAX_SERVICES_PER_REQUEST));
    }
    keys.iter()
        .map(|key| {
            catalogue
                .iter()
                .find(|service| &service.key == key)
                .ok_or_else(|| {
                    ApiError::not_found(
                        "plugin.bundled_service_unknown",
                        format!("The bundle has no service called {key}"),
                    )
                    .with_param("service", key)
                })
        })
        .collect()
}

/// Installs the plugins of the named services that are not installed yet: each from the repository
/// when it can be fetched there (RD-1260-02), from the bundle otherwise.
///
/// One plugin that fails does not stop the others: the answer lists what was installed and what
/// was not, and the person sees both. Every service is looked up before anything installs, so a
/// request naming an unknown one changes nothing. Like every install, the plugins' provider rows
/// are live at once — the accounts step can offer them straight away — and a first install of a
/// resolver or a sign-in plugin runs at once too (RD-170-12); what does not says so in
/// `restart_required`.
#[utoipa::path(
    post,
    path = "/api/v1/plugins/bundled/install",
    tag = "plugins",
    request_body = BundledInstallRequest,
    responses(
        (status = 200, body = BundledInstallResponse),
        (status = 400, body = crate::error::ErrorBody),
        (status = 404, body = crate::error::ErrorBody, description = "The bundle has no service of that key")
    )
)]
pub async fn install_bundled_services(
    State(state): State<AppState>,
    audit: crate::audit::AuditContext,
    Json(request): Json<BundledInstallRequest>,
) -> Result<Json<BundledInstallResponse>, ApiError> {
    let catalogue = state.admin.plugins.bundled_services();
    let chosen = chosen_services(&catalogue, &request.services)?;
    let installed = installed_versions(&state).await?;
    // Installed ones are skipped, and so is a plugin two named services share.
    let mut done: HashSet<PluginId> = installed.keys().copied().collect();
    let mut response = BundledInstallResponse {
        code: String::new(),
        message: String::new(),
        installed: Vec::new(),
        failed: Vec::new(),
        restart_required: false,
    };
    let wanted = chosen.iter().any(|service| {
        service
            .packages
            .iter()
            .any(|package| !done.contains(&package.manifest.id))
    });
    if wanted {
        // The wizard runs before the first scheduled refresh; without a network this fails
        // and every plugin comes from the bundle.
        state.admin.plugin_repositories.ensure_index().await;
    }
    for service in chosen {
        for package in &service.packages {
            if !done.insert(package.manifest.id) {
                continue;
            }
            match install_package(&state, &audit, package).await {
                Ok((installed, running, origin)) => {
                    response.restart_required |= !running;
                    response.installed.push(BundledPluginResponse {
                        id: installed.manifest.id,
                        name: installed.manifest.name,
                        plugin_type: installed.manifest.plugin_type.as_str().to_owned(),
                        installed_version: Some(installed.manifest.version.clone()),
                        version: installed.manifest.version,
                        origin,
                        repository_version: None,
                        repository_id: None,
                        installed_origin: Some(origin),
                        update: None,
                    });
                }
                Err(error) => response.failed.push(BundledInstallFailure {
                    service: service.key.clone(),
                    plugin_id: package.manifest.id,
                    name: package.manifest.name.clone(),
                    code: error.code().to_owned(),
                    message: error.message().to_owned(),
                }),
            }
        }
    }
    let result = if !response.failed.is_empty() {
        MessageResponse::new(
            "plugin.bundled_partly_installed",
            "Some plugins could not be installed",
        )
    } else if response.restart_required {
        MessageResponse::new(
            "plugin.bundled_installed_restart_required",
            "Services installed; some of their plugins run from the next start",
        )
    } else {
        MessageResponse::new("plugin.bundled_installed", "Services installed and running")
    };
    response.code = result.code;
    response.message = result.message;
    Ok(Json(response))
}

/// Installs one package, from the repository when it can be fetched there and from the bundle
/// otherwise; says whether it runs now and where it came from.
async fn install_package(
    state: &AppState,
    audit: &crate::audit::AuditContext,
    package: &rd_plugin_host::BundledPackage,
) -> Result<(rd_plugin_host::InstalledPackage, bool, PluginOrigin), ApiError> {
    if let Some((offer, bytes)) = state
        .admin
        .plugin_repositories
        .fetch_replacement(package)
        .await
    {
        match state.admin.plugins.install_bytes(bytes).await {
            Ok(installed) => {
                if let Err(error) = state.admin.plugin_repositories.record_install(&offer).await {
                    // As for an update: only a later withdrawal by a third-party repository
                    // loses its reach over this version.
                    tracing::warn!(%error, "could not record which repository a plugin came from");
                }
                let running = crate::plugin_handlers::register_installed(state, &installed).await?;
                audit_install(state, audit, &installed, Some(offer.repository_id.as_str())).await;
                return Ok((installed, running, PluginOrigin::Repository));
            }
            Err(error) => tracing::warn!(
                plugin = %package.manifest.name,
                %error,
                "the repository's version did not install; installing the bundled one"
            ),
        }
    }
    let installed = state
        .admin
        .plugins
        .install(package.path.clone())
        .await
        .map_err(crate::plugin_handlers::install_error)?;
    let running = crate::plugin_handlers::register_installed(state, &installed).await?;
    audit_install(state, audit, &installed, None).await;
    Ok((installed, running, PluginOrigin::Bundled))
}

async fn audit_install(
    state: &AppState,
    audit: &crate::audit::AuditContext,
    installed: &rd_plugin_host::InstalledPackage,
    repository: Option<&str>,
) {
    let mut event = crate::audit::AuditEvent::success(rd_core::AuditAction::PluginInstalled)
        .by(audit)
        .target("plugin", installed.manifest.id)
        .named(installed.manifest.name.clone())
        .detail("version", &installed.manifest.version)
        .detail(
            "source",
            if repository.is_some() {
                "repository"
            } else {
                "bundled"
            },
        );
    if let Some(repository) = repository {
        event = event.detail("repository", repository);
    }
    crate::audit::record(state, event).await;
}

/// Removes every installed version of every plugin of the named services (RD-180-14).
///
/// What the setup wizard's "Your services" step does with an unticked service. Like a delete in
/// the plugin manager, the provider rows go at once and the plugins stop at the next start. A
/// version an unfinished download is bound to refuses with `plugin.version_in_use` and keeps its
/// whole service — half a service would be a sign-in without its hoster — while the others
/// proceed; one that is not installed is skipped.
#[utoipa::path(
    post,
    path = "/api/v1/plugins/bundled/remove",
    tag = "plugins",
    request_body = BundledRemoveRequest,
    responses(
        (status = 200, body = BundledRemoveResponse),
        (status = 400, body = crate::error::ErrorBody),
        (status = 404, body = crate::error::ErrorBody, description = "The bundle has no service of that key")
    )
)]
pub async fn remove_bundled_services(
    State(state): State<AppState>,
    audit: crate::audit::AuditContext,
    Json(request): Json<BundledRemoveRequest>,
) -> Result<Json<BundledRemoveResponse>, ApiError> {
    let catalogue = state.admin.plugins.bundled_services();
    let chosen = chosen_services(&catalogue, &request.services)?;
    let _turn = state.admin.plugin_versions_turn.take().await;
    let installed = state.admin.plugins.list_installed().await?;
    let mut response = BundledRemoveResponse {
        code: String::new(),
        message: String::new(),
        removed: Vec::new(),
        failed: Vec::new(),
    };
    let mut changed = false;
    for service in chosen {
        if response.removed.contains(&service.key) {
            continue;
        }
        let versions: Vec<&rd_plugin_host::PluginManifest> = installed
            .iter()
            .filter(|manifest| service.contains(&manifest.id))
            .collect();
        if versions.is_empty() {
            continue;
        }
        let failure =
            |manifest: &rd_plugin_host::PluginManifest, error: ApiError| BundledInstallFailure {
                service: service.key.clone(),
                plugin_id: manifest.id,
                name: manifest.name.clone(),
                code: error.code().to_owned(),
                message: error.message().to_owned(),
            };
        let mut refused = false;
        for manifest in versions.iter().copied() {
            let id = manifest.id.to_string();
            if let Err(error) =
                crate::plugin_handlers::refuse_version_in_use(&state, &id, &manifest.version).await
            {
                response.failed.push(failure(manifest, error));
                refused = true;
            }
        }
        if refused {
            continue;
        }
        let mut complete = true;
        for manifest in versions {
            match crate::plugin_handlers::remove_installed_version(
                &state, &audit, manifest, "bundled",
            )
            .await
            {
                Ok(_) => changed = true,
                Err(error) => {
                    response.failed.push(failure(manifest, error));
                    complete = false;
                }
            }
        }
        if complete {
            response.removed.push(service.key.clone());
        }
    }
    if changed {
        // Now, as in the plugin manager: the accounts step must not offer a removed provider.
        state.admin.plugins.refresh_providers().await;
    }
    let result = if response.failed.is_empty() {
        MessageResponse::new(
            "plugin.bundled_removed",
            "Services removed; their plugins stop at the next start",
        )
    } else {
        MessageResponse::new(
            "plugin.bundled_partly_removed",
            "Some services could not be removed",
        )
    };
    response.code = result.code;
    response.message = result.message;
    Ok(Json(response))
}
