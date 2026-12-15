//! MCP tools for what a SABnzbd or NZBGet configuration would bring over (RD-1590-02,
//! RD-1590-04).
//!
//! The Usenet servers only as a preview: the file carries their passwords, and the owner decided
//! (2026-12-15) that the takeover happens in the interface alone, so such a file never has to go
//! through a model to be used. The preview answers without any password. Categories hold no
//! secret, so they may also be taken over here; the descriptions ask for the file without its
//! `[servers]` section (`Server*` lines) all the same.

use axum::extract::State;
use rd_api_admin::category_import;
use rd_api_core::{
    extract::{Json, Path},
    import_upload::{ImportFileBody, ImportFileUpload},
};
use rmcp::{handler::server::wrapper::Parameters, schemars, tool, tool_router};
use serde::{Deserialize, Serialize};

use super::params_handling::body;
use super::{
    RdMcpServer,
    error::{McpToolResult, respond},
};
use crate::{config_handlers, error_codes::parse_id};

/// A configuration file of SABnzbd or NZBGet, as base64.
#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct ForeignConfigParams {
    /// The file's bytes as base64 (standard alphabet; padding optional, line breaks ignored):
    /// `sabnzbd.ini` or `nzbget.conf` (at most 1 MiB) or a SABnzbd backup
    /// `sabnzbd_backup_*.zip` (at most 16 MiB; only its `sabnzbd.ini` is read).
    pub content: String,
    /// The file's name, for the record; the format is read from the content.
    #[serde(default)]
    pub file_name: Option<String>,
}

impl ForeignConfigParams {
    fn into_body(self) -> ImportFileBody {
        ImportFileBody::Json(ImportFileUpload {
            content: self.content,
            file_name: self.file_name,
            choices: None,
        })
    }
}

/// The file again, and the categories to take over from it.
#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct CategoryImportParams {
    /// The same file as for preview_category_import, as base64.
    pub content: String,
    #[serde(default)]
    pub file_name: Option<String>,
    /// The categories to take over, by the preview's key. action: create (default) or merge (into
    /// the category of the same name here, or the default for SABnzbd's `*`); storage_root_id
    /// and relative_path, optional, put it elsewhere than the preview said.
    pub categories: Vec<CategoryChoiceParam>,
}

/// One category to take over.
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
pub(crate) struct CategoryChoiceParam {
    pub key: String,
    /// `create` or `merge`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_root_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_path: Option<String>,
}

/// A category's default priority.
#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct CategoryPriorityParams {
    /// Category id (from list_configuration, section categories).
    pub id: String,
    /// `low`, `normal` or `high`; absent or null removes it.
    #[serde(default)]
    pub default_priority: Option<String>,
}

#[tool_router(router = foreign_import_router, vis = "pub(crate)")]
impl RdMcpServer {
    #[tool(
        description = "Preview the Usenet servers a SABnzbd (sabnzbd.ini or a sabnzbd_backup_*.zip) or NZBGet (nzbget.conf) configuration would bring over, as base64. Changes nothing. Per server: key, name (numbered when taken here), host, port, tls, username, has_password (never the password itself), max_connections, priority (the file's order compacted to 0, 1, 2 ...), enabled, quota_bytes (taken over with the action pause), status (ready, exists - same host, port and user as existing_id -, incomplete - no host -, refused with reason), hints (usenet_import.* codes: a relaxed certificate check stays strict here, a cipher list is not taken over, a quota has no reset day, 0 connections is taken over switched off, more than 32 are capped, a taken name is numbered), ignored (settings without a counterpart here) and selected (the default choice). The takeover is not offered as a tool: the file carries passwords, so the person takes the servers over in Settings > Usenet > Import servers. Refusals: import.too_large, import.not_utf8, import.format_unknown, import.not_zip, import.entry_missing, import.unsafe_name, import.bomb."
    )]
    pub async fn preview_usenet_server_import(
        &self,
        Parameters(params): Parameters<ForeignConfigParams>,
    ) -> McpToolResult {
        respond(
            rd_api_queue::usenet_import::preview_usenet_server_import(
                State(self.state.clone()),
                params.into_body(),
            )
            .await
            .map(|answer| answer.0),
        )
    }

    #[tool(
        description = "Preview the categories a SABnzbd (sabnzbd.ini or a sabnzbd_backup_*.zip) or NZBGet (nzbget.conf) configuration would bring over, as base64. Pass the file without its server section ([servers] in sabnzbd.ini, the Server* lines in nzbget.conf): the categories do not need it. Changes nothing. Per category: key, name, source_folder (the file's folder worked out to an absolute path, null when it cannot be), storage_root_id and relative_path (where it lands here: the storage root the folder lies on, else the default root and the name as a suggestion), on_storage_root, postprocess_level (none, repair, unpack, delete; null = global), default_priority (low, normal, high; null = none), script (named only, never taken over), status (ready; outside - the folder is a suggestion -; conflict - a category of the same name, ignoring case, is existing -; default_suggestion - SABnzbd's *, only for merging into the default category -; refused with reason), hints (category_import.* codes), ignored (settings without a counterpart) and selected. Refusals as preview_usenet_server_import: import.*."
    )]
    pub async fn preview_category_import(
        &self,
        Parameters(params): Parameters<ForeignConfigParams>,
    ) -> McpToolResult {
        respond(
            category_import::preview_category_import(State(self.state.clone()), params.into_body())
                .await
                .map(|answer| answer.0),
        )
    }

    #[tool(
        description = "Take categories over from the file preview_category_import read (the same base64 again; nothing is kept between the two calls). categories: [{key, action: create|merge, storage_root_id?, relative_path?}]. create makes a new category (refused with category.name_taken for a conflict, category_import.default_not_created for *); merge changes the existing one of the same name (or the default category for *) only where the file sets something: the folder when it lies on a storage root here or is given, postprocess_level and default_priority. Scripts are never taken over. Answers created, merged and refused ({key, code}: category_import.category_unknown, category_import.nothing_to_merge, category_import.no_storage_root, category.path_invalid, storage_root.not_found and the category routes' other codes). Refusals of the whole call: import.*, import.choices_invalid."
    )]
    pub async fn import_categories(
        &self,
        Parameters(params): Parameters<CategoryImportParams>,
    ) -> McpToolResult {
        let result = async {
            // The route parses the choices itself and refuses what it cannot read with
            // import.choices_invalid, as for the interface.
            let choices = serde_json::json!({ "categories": params.categories });
            let body = ImportFileBody::Json(ImportFileUpload {
                content: params.content,
                file_name: params.file_name,
                choices: Some(choices.to_string()),
            });
            let Json(outcome) =
                category_import::import_categories(State(self.state.clone()), body).await?;
            Ok(outcome)
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Set the priority a new package of a category gets when it brings none of its own (id from list_configuration, section categories, which shows default_priority): low, normal or high; null or absent removes it, so the packages stay at normal. Packages already in the queue keep theirs. Refused with category.not_found for an unknown id."
    )]
    pub async fn set_category_default_priority(
        &self,
        Parameters(params): Parameters<CategoryPriorityParams>,
    ) -> McpToolResult {
        let result = async {
            let id = parse_id(&params.id)?;
            let request = body(serde_json::json!({ "default_priority": params.default_priority }))?;
            let Json(stored) = config_handlers::set_category_default_priority(
                State(self.state.clone()),
                Path(id),
                Json(request),
            )
            .await?;
            Ok(stored)
        }
        .await;
        respond(result)
    }
}
