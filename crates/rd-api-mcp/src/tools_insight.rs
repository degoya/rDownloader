//! MCP tools for what the installation can tell you about itself (RD-120-29).
//!
//! Four surfaces that arrived after the toolbox was written and were checked rather than
//! assumed: the transfer statistics, the log store, the audit log and the site-rule catalogue.
//! They share a shape -- a caller asking why something happened, or whether it happened at
//! all -- and they are the surfaces where an assistant is most obviously better than a person
//! scrolling, because the filter arguments are exactly what a question already contains.
//!
//! What is deliberately not here: approving a diagnostic bundle, which is the person's approval
//! of what goes in (its preview is in `super::tools_operations` since RD-120-55). Writing a site
//! rule, left out here at first, is `super::tools_site_rules` since RD-120-32; the reasons in
//! full are in the coverage table in `rd-api/src/mcp_coverage.rs`.
//!
//! None of these answers carries a credential. The audit log names actors by id and the log
//! store holds messages the service wrote with the redaction `rd-diagnostics` applies on the
//! way in; `crates/rd-api/tests/mcp/mcp.rs` walks the answers looking for one anyway.

use axum::extract::State;
use rd_api_core::extract::{Json, Path as AxumPath, Query};
use rmcp::{handler::server::wrapper::Parameters, tool, tool_router};

use super::{
    RdMcpServer,
    error::{McpToolResult, respond},
    params_insight::{
        AuditQueryToolParams, DataClearToolParams, LogExportToolParams, LogQueryToolParams,
        SiteRuleGroupSwitchParams, SiteRuleSwitchParams, TransferStatsParams,
    },
};
use crate::{data_reset_handlers::DataClearRequest, site_rules_dto::SiteRuleSwitchRequest};

#[tool_router(router = insight_router, vis = "pub(crate)")]
impl RdMcpServer {
    #[tool(
        description = "Transfer statistics over a range: per-bucket volume, totals by kind and by provider, and the all-time figures. `range` is day, week, month or year; day gives hourly buckets, the rest daily ones."
    )]
    pub async fn get_transfer_stats(
        &self,
        Parameters(params): Parameters<TransferStatsParams>,
    ) -> McpToolResult {
        respond(
            crate::stats_handlers::transfer_stats(
                State(self.state.clone()),
                Query(crate::stats_handlers::TransferStatsParams {
                    range: params.range.unwrap_or_default().into(),
                }),
            )
            .await
            .map(|response| response.0),
        )
    }

    #[tool(
        description = "Traffic per Usenet server: the bytes each configured server delivered today (UTC), over the last 7, 30 and 365 days and in total, counted as the yEnc-encoded article bodies arrive (one to three per cent above the payload), with each server's quota (limit, action, used bytes, whether it is used up). Written every few seconds."
    )]
    pub async fn get_usenet_server_traffic(&self) -> McpToolResult {
        respond(
            crate::stats_handlers::usenet_server_traffic(State(self.state.clone()))
                .await
                .map(|response| response.0),
        )
    }

    #[tool(
        description = "Speed per hoster over a range (day, week, month, year; counted per UTC day, so day is yesterday and today): average and highest speed (over ten seconds) and volume per hoster and for all downloads together (`overall`). Only time in which something was downloading counts, once however many files ran. `hoster` null is all addresses no plugin knows, `via` the service whose account fetched the files. `verdict` is an indication, not proof: too_little (under a minute measured), own_limit (a speed limit of rDownloader was nearly used up at least half the time), nothing_to_compare (nothing else was measured for a minute), line_full (it, or everything loaded beside it, reached three quarters of the highest speed seen), hoster_slower (below that). Torrents and recordings are in no figure. Written every few seconds."
    )]
    pub async fn get_hoster_speed(
        &self,
        Parameters(params): Parameters<TransferStatsParams>,
    ) -> McpToolResult {
        respond(
            crate::hoster_speed_handlers::hoster_speed(
                State(self.state.clone()),
                Query(crate::stats_handlers::TransferStatsParams {
                    range: params.range.unwrap_or_default().into(),
                }),
            )
            .await
            .map(|response| response.0),
        )
    }

    #[tool(
        description = "Read the service log. Every argument is a filter and all are optional: level (this one and more severe), component prefix, exact stable code, correlation_id, a case-insensitive search in the message, since/until as RFC 3339, and limit (1-500). `full_page` true means there are older records; page back with before_id."
    )]
    pub async fn list_log_records(
        &self,
        Parameters(params): Parameters<LogQueryToolParams>,
    ) -> McpToolResult {
        respond(
            crate::diagnostics_handlers::list_log_records(
                State(self.state.clone()),
                Query(crate::diagnostics_dto::LogQueryParams {
                    level: params.level,
                    component: params.component,
                    code: params.code,
                    correlation_id: params.correlation_id,
                    search: params.search,
                    since: params.since,
                    until: params.until,
                    before_id: params.before_id,
                    limit: params.limit,
                }),
            )
            .await
            .map(|mut response| {
                // The same entry once more, for the copy button; export_log_records has it.
                for record in &mut response.0.records {
                    record.copy_text = None;
                }
                response.0
            }),
        )
    }

    #[tool(
        description = "The service log as text to pass on, for a support request or an issue: the filters of list_log_records, newest first, redacted like the diagnostic bundle (credentials, file, server and account names, addresses, links and paths are taken out; a title in plain words can remain). limit is 200 when absent and 1000 at most; `limit_reached` true means older matching entries are missing."
    )]
    pub async fn export_log_records(
        &self,
        Parameters(params): Parameters<LogExportToolParams>,
    ) -> McpToolResult {
        respond(
            crate::log_export_handlers::export_log_text(
                &self.state,
                crate::diagnostics_dto::LogExportParams {
                    level: params.level,
                    component: params.component,
                    code: params.code,
                    correlation_id: params.correlation_id,
                    search: params.search,
                    since: params.since,
                    until: params.until,
                    limit: Some(params.limit.unwrap_or(200).min(1000)),
                },
            )
            .await,
        )
    }

    #[tool(
        description = "Read the audit log: who did what, when, and whether it succeeded. Every argument is an optional filter -- action, outcome (success|failure), actor_kind, actor_id, via (how the action came: rest|mcp|capture|compat|internal; every record shows it, a call through this server is mcp), target_kind, target_id, trace_id, since/until as RFC 3339, limit (1-500). The answer lists every action word it knows, so an unfamiliar one can be looked up there."
    )]
    pub async fn list_audit_records(
        &self,
        Parameters(params): Parameters<AuditQueryToolParams>,
    ) -> McpToolResult {
        respond(
            crate::audit_handlers::list_audit_records(
                State(self.state.clone()),
                Query(crate::audit_dto::AuditQueryParams {
                    action: params.action,
                    outcome: params.outcome,
                    actor_kind: params.actor_kind,
                    actor_id: params.actor_id,
                    via: params.via,
                    target_kind: params.target_kind,
                    target_id: params.target_id,
                    trace_id: params.trace_id,
                    since: params.since,
                    until: params.until,
                    before_id: params.before_id,
                    limit: params.limit,
                }),
            )
            .await
            .map(|response| response.0),
        )
    }

    #[tool(
        description = "How many records a clear would remove right now: the service log, the audit log, the transfer statistics, the notification history (its finished deliveries only), the pending notifications, the storage history (rows not still running) and the content index, each counted separately. Ask this before clearing anything, and say the numbers to the person."
    )]
    pub async fn get_data_reset_preview(&self) -> McpToolResult {
        respond(
            crate::data_reset_handlers::data_reset_preview(State(self.state.clone()))
                .await
                .map(|response| response.0),
        )
    }

    #[tool(
        description = "What a clean-up would remove from the data directory right now, and what stays: database copies and encrypted archives from before updates (pre_update), database copies from before migrations (pre_migration) and compiled plugin code (plugin_cache), each as kept_files/kept_bytes and removable_files/removable_bytes. Behind a proven update (update_proven) only the newest copy of each kind stays, and after retention_days (the update_backup_retention_days setting, 0 = for good) that one goes too; an update not proven keeps all of them. Compiled code no installed plugin uses, from an older Wasmtime, or beyond 256 MiB is removable. And the database file (database): file_bytes, free_bytes (free pages inside it), event_rows/event_bytes, the subscription archive's item_rows/item_bytes and item_key_rows (keys of compacted items), compactable_items/compactable_bytes (skipped or dismissed items older than item_retention_days, the subscription_item_retention_days setting, 0 = for good; they keep only their key, so a feed still listing them brings nothing back) and removable_bytes (about how much smaller the file gets). incremental=false means a file from before 1.24 that the clean-up rewrites once; rewrite_refused says why it would not now (system.cleanup_rewrite_busy while something downloads, system.cleanup_rewrite_no_space without room for a second copy). Read-only; say the numbers before clean_up_data_directory."
    )]
    pub async fn get_cleanup_preview(&self) -> McpToolResult {
        respond(
            crate::system_cleanup::cleanup_preview(State(self.state.clone()))
                .await
                .map(|response| response.0),
        )
    }

    #[tool(
        description = "Remove what get_cleanup_preview names as removable: old database copies and archives before updates and migrations, compiled plugin code nothing uses (it compiles again if a plugin needs it), the details of old skipped or dismissed subscription items (their keys stay), and the free pages of the database file, which a file from before 1.24 gets back through one rewrite (refused with rewrite_refused while something downloads or without room for a second copy; the rest runs anyway). The service runs the same clean-up, without the rewrite, ten minutes after every start and daily. Irreversible, so it asks first: a call without a `confirmation` code changes nothing and answers with a question for the person and a code; call again with confirmed=true and that code only after the person agreed. Answers what stayed and what went (database.compactable_items: items compacted, database.removable_bytes: how much smaller the file became); downloads, settings and pending or queued subscription items are untouched."
    )]
    pub async fn clean_up_data_directory(
        &self,
        Parameters(params): Parameters<DataClearToolParams>,
    ) -> McpToolResult {
        if let Some(question) = self.ask_first(
            "clean_up_data_directory",
            params.confirmation.as_deref(),
            "Remove old backups before updates, unused compiled plugin code and the details of old skipped subscription items, and shrink the database file.",
        ) {
            return question;
        }
        respond(
            crate::system_cleanup::run_cleanup(
                State(self.state.clone()),
                crate::audit::AuditContext::current(),
                Json(DataClearRequest {
                    confirmed: params.confirmed,
                }),
            )
            .await
            .map(|response| response.0),
        )
    }

    #[tool(
        description = "Empty the service log so a test run starts from nothing. Irreversible, so it asks first: a call without a `confirmation` code changes nothing and answers with a question for the person and a code; call again with confirmed=true and that code only after the person agreed. Downloads, packages and settings are untouched; the audit log and the statistics are left alone."
    )]
    pub async fn clear_log_records(
        &self,
        Parameters(params): Parameters<DataClearToolParams>,
    ) -> McpToolResult {
        if let Some(question) = self.ask_first(
            "clear_log_records",
            params.confirmation.as_deref(),
            "Empty the service log.",
        ) {
            return question;
        }
        respond(
            crate::data_reset_handlers::clear_log_records(
                State(self.state.clone()),
                crate::audit::AuditContext::current(),
                Json(DataClearRequest {
                    confirmed: params.confirmed,
                }),
            )
            .await
            .map(|response| response.0),
        )
    }

    #[tool(
        description = "Empty the audit log. Irreversible, so it asks first: a call without a `confirmation` code changes nothing and answers with a question for the person and a code; call again with confirmed=true and that code only after the person agreed. The clear writes itself into the emptied log as its first entry -- when, by which credential, and how many records went -- so the log is never empty with nothing saying why. The service log and the statistics are left alone."
    )]
    pub async fn clear_audit_records(
        &self,
        Parameters(params): Parameters<DataClearToolParams>,
    ) -> McpToolResult {
        if let Some(question) = self.ask_first(
            "clear_audit_records",
            params.confirmation.as_deref(),
            "Empty the audit log.",
        ) {
            return question;
        }
        respond(
            crate::data_reset_handlers::clear_audit_records(
                State(self.state.clone()),
                crate::audit::AuditContext::current(),
                Json(DataClearRequest {
                    confirmed: params.confirmed,
                }),
            )
            .await
            .map(|response| response.0),
        )
    }

    #[tool(
        description = "Empty the transfer statistics: the per-bucket history behind the charts, the all-time totals and the traffic per Usenet server (a server's quota figure stays). Irreversible, so it asks first: a call without a `confirmation` code changes nothing and answers with a question for the person and a code; call again with confirmed=true and that code only after the person agreed. The queue itself is untouched, as are the service log and the audit log."
    )]
    pub async fn clear_transfer_stats(
        &self,
        Parameters(params): Parameters<DataClearToolParams>,
    ) -> McpToolResult {
        if let Some(question) = self.ask_first(
            "clear_transfer_stats",
            params.confirmation.as_deref(),
            "Empty the transfer statistics.",
        ) {
            return question;
        }
        respond(
            crate::data_reset_handlers::clear_transfer_stats(
                State(self.state.clone()),
                crate::audit::AuditContext::current(),
                Json(DataClearRequest {
                    confirmed: params.confirmed,
                }),
            )
            .await
            .map(|response| response.0),
        )
    }

    #[tool(
        description = "Empty the notification history: every delivered or failed delivery. Deliveries still queued or retrying stay, because they are notifications not yet sent. Irreversible, so it asks first: a call without a `confirmation` code changes nothing and answers with a question for the person and a code; call again with confirmed=true and that code only after the person agreed. Destinations, rules, the logs and the statistics are untouched."
    )]
    pub async fn clear_notification_deliveries(
        &self,
        Parameters(params): Parameters<DataClearToolParams>,
    ) -> McpToolResult {
        if let Some(question) = self.ask_first(
            "clear_notification_deliveries",
            params.confirmation.as_deref(),
            "Empty the notification history.",
        ) {
            return question;
        }
        respond(
            crate::data_reset_handlers::clear_notification_deliveries(
                State(self.state.clone()),
                crate::audit::AuditContext::current(),
                Json(DataClearRequest {
                    confirmed: params.confirmed,
                }),
            )
            .await
            .map(|response| response.0),
        )
    }

    #[tool(
        description = "Discard the notifications not yet sent: every delivery still queued or retrying is deleted, so it is never sent. Irreversible, so it asks first: a call without a `confirmation` code changes nothing and answers with a question for the person and a code; call again with confirmed=true and that code only after the person agreed. Delivered and failed deliveries stay in the history, as do destinations, rules, the logs and the statistics."
    )]
    pub async fn discard_pending_notification_deliveries(
        &self,
        Parameters(params): Parameters<DataClearToolParams>,
    ) -> McpToolResult {
        if let Some(question) = self.ask_first(
            "discard_pending_notification_deliveries",
            params.confirmation.as_deref(),
            "Discard the notifications not yet sent.",
        ) {
            return question;
        }
        respond(
            crate::data_reset_handlers::discard_pending_notification_deliveries(
                State(self.state.clone()),
                crate::audit::AuditContext::current(),
                Json(DataClearRequest {
                    confirmed: params.confirmed,
                }),
            )
            .await
            .map(|response| response.0),
        )
    }

    #[tool(
        description = "Empty the storage history: the recorded verified moves and duplicate links. Rows of an operation still running stay, because it will record how it ended. Irreversible, so it asks first: a call without a `confirmation` code changes nothing and answers with a question for the person and a code; call again with confirmed=true and that code only after the person agreed. No file is moved or deleted, and an interrupted move is still carried on at the next start."
    )]
    pub async fn clear_storage_operations(
        &self,
        Parameters(params): Parameters<DataClearToolParams>,
    ) -> McpToolResult {
        if let Some(question) = self.ask_first(
            "clear_storage_operations",
            params.confirmation.as_deref(),
            "Empty the storage history.",
        ) {
            return question;
        }
        respond(
            crate::data_reset_handlers::clear_storage_operations(
                State(self.state.clone()),
                crate::audit::AuditContext::current(),
                Json(DataClearRequest {
                    confirmed: params.confirmed,
                }),
            )
            .await
            .map(|response| response.0),
        )
    }

    #[tool(
        description = "Empty the content index, so duplicate detection by content starts from nothing. Irreversible, so it asks first: a call without a `confirmation` code changes nothing and answers with a question for the person and a code; call again with confirmed=true and that code only after the person agreed. No file and no download is touched, but until a file is indexed again it is neither reported as a content duplicate nor accepted as the original of a dedupe link. check_content_index (also run at every start) re-indexes the finished downloads still in the queue whose SHA-256 is known and whose file is still in place; anything else comes back only when downloaded again."
    )]
    pub async fn clear_content_index(
        &self,
        Parameters(params): Parameters<DataClearToolParams>,
    ) -> McpToolResult {
        if let Some(question) = self.ask_first(
            "clear_content_index",
            params.confirmation.as_deref(),
            "Empty the content index.",
        ) {
            return question;
        }
        respond(
            crate::data_reset_handlers::clear_content_index(
                State(self.state.clone()),
                crate::audit::AuditContext::current(),
                Json(DataClearRequest {
                    confirmed: params.confirmed,
                }),
            )
            .await
            .map(|response| response.0),
        )
    }

    #[tool(
        description = "List the release-page rules that turn a link on a page into the files behind it: every rule of this installation, with its group, whether each is switched on, and whether it is active (a rule in a switched-off group is on but not active), its `description`, and its `origin`: kind import (an imported export file), editor, mcp, example (one of the examples for free sites the app brings, switched off at first), or unknown (stored before 1.20, or from the signed file of 1.20 to 1.22). Rules carry no signature; an export file brings each rule with its switch."
    )]
    pub async fn list_site_rules(&self) -> McpToolResult {
        respond(
            crate::site_rules_handlers::list_site_rules(State(self.state.clone()))
                .await
                .map(|response| response.0),
        )
    }

    #[tool(
        description = "Switch one site rule on or off by its own identifier. Reversible, and it changes nothing about work already collected."
    )]
    pub async fn set_site_rule_enabled(
        &self,
        Parameters(params): Parameters<SiteRuleSwitchParams>,
    ) -> McpToolResult {
        respond(
            crate::site_rules_handlers::set_site_rule_enabled(
                State(self.state.clone()),
                AxumPath(params.id),
                Json(SiteRuleSwitchRequest {
                    enabled: params.enabled,
                }),
            )
            .await
            .map(|response| response.0),
        )
    }

    #[tool(
        description = "Switch a whole group of site rules on or off. A rule in a switched-off group stays on but is not active, so switching the group back restores what each rule was."
    )]
    pub async fn set_site_rule_group_enabled(
        &self,
        Parameters(params): Parameters<SiteRuleGroupSwitchParams>,
    ) -> McpToolResult {
        respond(
            crate::site_rules_handlers::set_site_rule_group_enabled(
                State(self.state.clone()),
                AxumPath(params.group),
                Json(SiteRuleSwitchRequest {
                    enabled: params.enabled,
                }),
            )
            .await
            .map(|response| response.0),
        )
    }
}
