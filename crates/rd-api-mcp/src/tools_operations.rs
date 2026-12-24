//! MCP tools for how the installation is doing: power, reconnect, metrics, the diagnostic
//! bundle's preview, plugin runs and catalogues, remote-job providers and an account's hosters
//! (RD-120-55).
//!
//! Each was out under RD-120-29 as "a panel", "the form drawing itself" or "the person at the
//! machine's business". Checked against the owner's line instead, none of these hands out a
//! secret, takes one in, gives a consent or changes something outside this machine
//! irreversibly. What does is not here, and the coverage table (`rd-api/src/mcp_coverage.rs`)
//! says so row by row: approving and fetching a diagnostic bundle (the approval is the person's),
//! and reconnecting (a new public address, and the old one is gone). The power tools can read a
//! countdown and stop one; nothing here starts a standby or a shutdown.

use axum::{extract::State, http::HeaderMap};
use rd_api_core::extract::{Json, Path, Query};
use rmcp::{
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock},
    tool, tool_router,
};

use super::{
    RdMcpServer,
    error::{McpToolResult, api_error, json_result, parse_id, respond},
    params_config::IdParams,
    params_insight::RemoteJobProvidersParams,
    params_remaining::{PluginMessagesParams, PluginUpdateSettingsParams},
};
use crate::ApiError;

#[tool_router(router = operations_router, vis = "pub(crate)")]
impl RdMcpServer {
    #[tool(
        description = "Read the power state: which completion action (standby, shutdown, ...) is set and whether it lacks the local approval it needs, whether one is counting down right now and when it fires, whether quiet hours are in force and until when, until when they hold notifications back (to go out as one summary per destination), whether the machine is being kept awake, and whether it should be and is not (inhibit_failed: the system refused, or ended the lock)."
    )]
    pub async fn get_power_status(&self) -> McpToolResult {
        let Json(status) = crate::power_handlers::power_status(State(self.state.clone())).await;
        json_result(&status)
    }

    #[tool(
        description = "Stop a standby or shutdown that is counting down, so the machine stays on. The cycle counts as handled and does not start again by itself. Answers power.nothing_pending when nothing was counting down. Whether a finished queue may power the machine down at all is a setting (update_settings)."
    )]
    pub async fn cancel_power_action(&self) -> McpToolResult {
        respond(
            crate::power_handlers::cancel_power_action(State(self.state.clone()))
                .await
                .map(|Json(answer)| answer),
        )
    }

    #[tool(
        description = "Read the reconnect state: whether reconnecting is switched on, whether one is running, how the last attempt went, when the next may run, and which hosters are holding back for an address limit. The event reconnect.changed announces the end of an attempt to the same permission area, api:admin. Reconnecting itself is not available here; it changes the public address, which cannot be undone."
    )]
    pub async fn get_reconnect_status(&self) -> McpToolResult {
        respond(
            crate::reconnect_handlers::reconnect_status(State(self.state.clone()))
                .await
                .map(|Json(answer)| answer),
        )
    }

    #[tool(
        description = "Read the Prometheus metrics exposition as text: queue gauges, transfer counters, uptime. Costs the api:metrics permission, like the scrape route."
    )]
    pub async fn get_metrics(&self) -> McpToolResult {
        let result = async {
            let response =
                crate::metrics::scrape_metrics(State(self.state.clone()), HeaderMap::new()).await?;
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .map_err(anyhow::Error::new)?;
            Ok::<_, ApiError>(String::from_utf8_lossy(&bytes).into_owned())
        }
        .await;
        // Text rather than a JSON string: the exposition is line-oriented, and escaping every
        // newline would make it unreadable to the caller it is for.
        match result {
            Ok(text) => Ok(CallToolResult::success(vec![ContentBlock::text(text)])),
            Err(error) => Ok(api_error(error)),
        }
    }

    #[tool(
        description = "Preview what a diagnostic bundle would contain: each entry (versions, configuration, system-checks, doctor, recent-errors: warnings and errors with only allowlisted fields kept and file, server and subscription names, message ids, URLs and paths scrubbed from their texts, notifications: targets, rules and recent deliveries without endpoints or wording, queue: packages and downloads by state, stage and error code without names), how many items it holds, what was redacted from it (for recent-errors also how many values were removed, per field and per kind), and what no bundle ever contains. Only a preview: approving and writing the bundle is the person's, in the web UI."
    )]
    pub async fn preview_diagnostic_bundle(&self) -> McpToolResult {
        respond(
            crate::diagnostics_handlers::preview_diagnostic_bundle(State(self.state.clone()))
                .await
                .map(|Json(answer)| answer),
        )
    }

    #[tool(
        description = "List one plugin's newest recorded runs (id from list_configuration section plugins): operation, outcome (ok, failed, crash, timeout, ...), stable error class, a redacted message, when and how long. The correlation_id matches list_log_records."
    )]
    pub async fn list_plugin_executions(
        &self,
        Parameters(params): Parameters<IdParams>,
    ) -> McpToolResult {
        respond(
            crate::plugin_handlers::list_plugin_executions(
                State(self.state.clone()),
                Path(params.id),
            )
            .await
            .map(|Json(answer)| answer),
        )
    }

    #[tool(
        description = "List plugin updates and what the enabled plugin repositories offer: per update the installed and the offered version, its publisher key, the permissions it asks for, what it claims beyond the installed version, its release notes and whether it is set to install automatically (its own policy, or the switch for all plugins, get_plugin_update_settings). `adds_permissions` true: it claims more and waits for the person's click, automatic or not. `added_permissions` names what is new per kind: granted, http_domains and stream_hosts (addresses it talks to), download_domains, links (host patterns, `<scheme>://`, `.<container>`, `generic` = any address no other plugin takes), credentials (`account:<provider>`, `secret:<reference>:<host>` and `cookies:<host>` = where they are sent, `link_key:<host>`), kind_access (package files its type may read, rename, upload). `package_compared` false: only the index was compared so far, which names no links or credentials. Installing stays in the interface, where the person sees the preview and confirms it."
    )]
    pub async fn list_plugin_updates(&self) -> McpToolResult {
        respond(
            crate::plugin_repository_handlers::list_plugin_updates(State(self.state.clone()))
                .await
                .map(|Json(answer)| answer),
        )
    }

    #[tool(
        description = "Read whether every installed plugin installs its updates automatically (automatic_updates). When it is off, each plugin's own update policy applies."
    )]
    pub async fn get_plugin_update_settings(&self) -> McpToolResult {
        respond(
            crate::plugin_update_policy::get_plugin_update_settings(State(self.state.clone()))
                .await
                .map(|Json(answer)| answer),
        )
    }

    #[tool(
        description = "Switch automatic updates for every installed plugin on or off. On: the repository check installs each plugin's newer version by itself, for plugins installed later too. Off: each plugin's own policy applies again; the per-plugin policies are never changed by this switch. Either way an update that asks for a new permission waits for the person's click, a plugin rolled back or under test keeps the version it runs, and an installed update becomes active only after a restart."
    )]
    pub async fn set_plugin_update_settings(
        &self,
        Parameters(params): Parameters<PluginUpdateSettingsParams>,
    ) -> McpToolResult {
        respond(
            crate::plugin_update_policy::set_plugin_update_settings(
                State(self.state.clone()),
                crate::audit::AuditContext::current(),
                Json(crate::plugin_update_policy::PluginUpdateSettingsRequest {
                    automatic_updates: params.automatic_updates,
                }),
            )
            .await
            .map(|Json(answer)| answer),
        )
    }

    #[tool(
        description = "Read the installed plugins' own message catalogue for one language: the text behind the stable codes a plugin answers with (its settings labels, its error codes)."
    )]
    pub async fn get_plugin_messages(
        &self,
        Parameters(params): Parameters<PluginMessagesParams>,
    ) -> McpToolResult {
        respond(
            crate::plugin_handlers::plugin_messages(State(self.state.clone()), Path(params.locale))
                .await
                .map(|Json(answer)| answer),
        )
    }

    #[tool(
        description = "List the provider services an installed plugin can run a remote job for. An account whose provider is not listed is refused by submit_remote_job with remote_job.no_plugin. With `container` (torrent, nzb, dlc, rsdf) only the providers whose plugin takes that file format are listed; `nzb` names the accounts submit_nzb_import_remote_job can hand an NZB import to."
    )]
    pub async fn list_remote_job_providers(
        &self,
        Parameters(params): Parameters<RemoteJobProvidersParams>,
    ) -> McpToolResult {
        respond(
            crate::remote_job_handlers::list_remote_job_providers(
                State(self.state.clone()),
                Query(crate::remote_job_handlers::RemoteJobProvidersQuery {
                    container: params.container,
                }),
            )
            .await
            .map(|Json(answer)| answer),
        )
    }

    #[tool(
        description = "List the hoster domains one premium account can download from (id from list_configuration section accounts), as its provider reports them; cached for an hour. No credential is included. A download of a listed hoster may start on this account: each start takes the hoster's own account first, then the first covering account not at its limit for that hoster; one that hits it (.limit_reached, .host_unavailable, .temporarily_unavailable) is skipped for that hoster until the wait ends, and .host_unsupported drops the hoster from this list until the next fetch."
    )]
    pub async fn list_account_hosters(
        &self,
        Parameters(params): Parameters<IdParams>,
    ) -> McpToolResult {
        let result = async {
            let id = parse_id(&params.id)?;
            let Json(answer) =
                crate::hosters::list_account_hosters(State(self.state.clone()), Path(id)).await?;
            Ok(answer)
        }
        .await;
        respond(result)
    }
}
