//! MCP tools for the credential-bearing configuration: accounts, proxies and NNTP servers.
//!
//! ## No secret passes through here
//!
//! None of these tools takes or returns a password, an API key, a cookie jar or a vault
//! reference. A row is created, renamed, re-pointed, switched off and deleted from here; the
//! credential itself is typed into the web UI, which is the one surface where it is entered
//! deliberately and never travels through a model's context. Update tools merge onto the
//! stored row, so an edit that does not mention the credential keeps it -- for the address it was
//! entered for: one that names another host, port, scheme or provider is refused with
//! `credentials.address_changed` (RD-1650-08) and finished in the web UI.
//!
//! The one tool that is handed credentials is `preview_account_import` (RD-1590-01): the account
//! file a person passes in holds passwords, encrypted, and the preview answers without any of
//! them. Taking the accounts over is no tool at all (owner, 2026-12-15).

use axum::extract::State;
use rd_api_core::extract::{Json, Path as AxumPath};
use rmcp::{handler::server::wrapper::Parameters, schemars, tool, tool_router};

use super::{
    RdMcpServer,
    error::{McpToolResult, parse_id, parse_ids, respond},
    params_config::{
        AccountOrderParams, CreateAccountParams, CreateProxyProfileParams,
        CreateUsenetServerParams, IdParams, SetUsenetQuotaParams, UpdateAccountParams,
        UpdateProxyProfileParams, UpdateUsenetServerParams, clearing, merged,
    },
};
use crate::{
    ApiError,
    account_import::AccountImportPreviewRequest,
    container_upload::JsonOrMultipart,
    dto::{
        AccountOrderRequest, CreateAccountRequest, CreateProxyProfileRequest,
        CreateUsenetServerRequest, SetUsenetQuotaRequest, UpdateAccountRequest,
        UpdateUsenetServerRequest,
    },
};

/// An account file to preview, as base64.
#[derive(serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct AccountImportFileParams {
    /// The file's bytes as base64 (standard alphabet; padding optional, line breaks ignored).
    /// The account file at most 4 MiB, a backup at most 48 MiB.
    pub content: String,
    /// The file's name; one ending in .jd2backup or .zip is read as a backup.
    #[serde(default)]
    pub file_name: Option<String>,
}

#[tool_router(router = credentials_router, vis = "pub(crate)")]
impl RdMcpServer {
    #[tool(
        description = "Create a provider account. Metadata only: the password or API key is entered in the web UI afterwards, and no tool accepts one. Several accounts may cover one hoster: a download falls back to the next one when an account hits its limit for that hoster, without spending a retry. A new account goes to the end of the account order (set_account_order)."
    )]
    pub async fn create_account(
        &self,
        Parameters(params): Parameters<CreateAccountParams>,
    ) -> McpToolResult {
        let result = async {
            let request = CreateAccountRequest {
                provider: params.provider,
                label: params.label,
                username: params.username,
                credential_mode: params.credential_mode.map(Into::into),
                secret: None,
                cookies: None,
                proxy_profile_id: params
                    .proxy_profile_id
                    .as_deref()
                    .map(parse_id)
                    .transpose()?,
                enabled: params.enabled.unwrap_or(true),
            };
            Ok(
                crate::config_handlers::create_account(State(self.state.clone()), Json(request))
                    .await?
                    .1
                    .0,
            )
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Change a provider account's metadata. Only the fields you pass are changed. The stored credential is kept while the provider stays the same: another provider for an account that has one is refused (credentials.address_changed, params.field secret or cookies); change that one in the web UI, where the credential is entered again."
    )]
    pub async fn update_account(
        &self,
        Parameters(params): Parameters<UpdateAccountParams>,
    ) -> McpToolResult {
        let result = async {
            let id: rd_core::AccountId = parse_id(&params.id)?;
            let current = self
                .state
                .database
                .list_accounts()
                .await?
                .into_iter()
                .find(|account| account.id == id)
                .ok_or_else(crate::error_codes::account_not_found)?;
            let cleared = clearing(
                params.clear.as_ref(),
                &["username", "credential_mode", "proxy_profile_id"],
            )?;
            let request = UpdateAccountRequest {
                provider: params.provider.unwrap_or(current.provider),
                label: params.label.unwrap_or(current.label),
                username: merged(&cleared, "username", params.username, current.username),
                credential_mode: merged(
                    &cleared,
                    "credential_mode",
                    params.credential_mode.map(Into::into),
                    current.credential_mode,
                ),
                secret: None,
                cookies: None,
                clear_secret: false,
                clear_cookies: false,
                proxy_profile_id: merged(
                    &cleared,
                    "proxy_profile_id",
                    params
                        .proxy_profile_id
                        .as_deref()
                        .map(parse_id)
                        .transpose()?,
                    current.proxy_profile_id,
                ),
                enabled: params.enabled.unwrap_or(current.enabled),
            };
            Ok(crate::config_handlers::update_account(
                State(self.state.clone()),
                AxumPath(id),
                Json(request),
            )
            .await?
            .0)
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Set the order of the provider accounts: account_ids names every account id exactly once, first to last (get_config section accounts lists them with sort_order). Among the multihosters that cover a hoster, the first free one in this order gets its links; the hoster's own account still comes first. A missing, repeated or unknown id is refused with account.order_incomplete or account.order_unknown and changes nothing."
    )]
    pub async fn set_account_order(
        &self,
        Parameters(params): Parameters<AccountOrderParams>,
    ) -> McpToolResult {
        let result = async {
            let account_ids: Vec<rd_core::AccountId> = parse_ids(&params.account_ids)?;
            Ok(crate::config_handlers::set_account_order(
                State(self.state.clone()),
                Json(AccountOrderRequest { account_ids }),
            )
            .await?
            .0)
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Preview the provider accounts of a JDownloader 2 account file, as base64: the encrypted cfg/org.jdownloader.settings.AccountSettings.accounts.ejs, or a .jd2backup backup holding it. Read only; nothing is created. Answers every account with its entry number, host, provider (slug and name), user, whether it was switched on there, and a status: importable, duplicate (same provider and user here already, case ignored), no_provider, needs_sign_in (OAuth, cookies, an empty or unfitting field, or a host whose format is not confirmed yet) or no_account_needed. Never a password, key or cookie. Taking the accounts over is done in the web UI only (Settings > Accounts > Import accounts), so the file with the passwords never passes through a tool. A damaged file is refused with account_import.* (too_large, length_invalid, padding_invalid, not_utf8, not_json, shape_invalid), a backup without a readable account file with import.*."
    )]
    pub async fn preview_account_import(
        &self,
        Parameters(params): Parameters<AccountImportFileParams>,
    ) -> McpToolResult {
        let body = JsonOrMultipart::Json(AccountImportPreviewRequest {
            content: params.content,
            file_name: params.file_name,
        });
        respond(
            crate::account_import::preview_account_import(State(self.state.clone()), body)
                .await
                .map(|answer| answer.0),
        )
    }

    #[tool(
        description = "Delete one provider account and its stored credential. Destructive and refused while unfinished downloads still use it."
    )]
    pub async fn delete_account(&self, Parameters(params): Parameters<IdParams>) -> McpToolResult {
        let result = async {
            let id: rd_core::AccountId = parse_id(&params.id)?;
            Ok(
                crate::config_handlers::delete_account(State(self.state.clone()), AxumPath(id))
                    .await?
                    .0,
            )
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Create a proxy profile from a credential-free URL such as socks5://10.0.0.2:1080. A proxy that needs a login is set up in the web UI. By default the service resolves and checks an address a stranger named and asks the proxy for a tunnel to that address (the proxy must allow CONNECT to the target's port); resolves_names true hands the proxy the name instead, for a network where only the proxy can resolve. A tunnel the proxy refuses fails as proxy.tunnel_refused with its status."
    )]
    pub async fn create_proxy_profile(
        &self,
        Parameters(params): Parameters<CreateProxyProfileParams>,
    ) -> McpToolResult {
        let request = CreateProxyProfileRequest {
            name: params.name,
            kind: params.kind.into(),
            endpoint: params.endpoint,
            username: None,
            password: None,
            resolves_names: params.resolves_names.unwrap_or(false),
        };
        respond(
            crate::config_handlers::create_proxy_profile(
                State(self.state.clone()),
                crate::audit::AuditContext::current(),
                Json(request),
            )
            .await
            .map(|created| created.1.0),
        )
    }

    #[tool(
        description = "Change one proxy profile's name, type, address or whether it resolves names itself (resolves_names; see create_proxy_profile); only the fields you pass are changed. A stored login is kept only while the address keeps its scheme, host and port: a new address for a profile with a login is refused (proxy.password_host_changed), because the password is never sent to another host; set that one in the web UI. Every change is audited."
    )]
    pub async fn update_proxy_profile(
        &self,
        Parameters(params): Parameters<UpdateProxyProfileParams>,
    ) -> McpToolResult {
        let result = async {
            let id: rd_core::ProxyProfileId = parse_id(&params.id)?;
            let current = self
                .state
                .database
                .proxy_profile(id)
                .await?
                .ok_or_else(|| ApiError::not_found("proxy.not_found", "Proxy profile not found"))?;
            let request = CreateProxyProfileRequest {
                name: params.name.unwrap_or(current.name),
                kind: params.kind.map_or(current.kind, Into::into),
                endpoint: params
                    .endpoint
                    .unwrap_or_else(|| current.endpoint.to_string()),
                // Carried over so the stored password keeps a username to pair with; the
                // password itself never leaves the vault.
                username: current.username,
                password: None,
                resolves_names: params.resolves_names.unwrap_or(current.resolves_names),
            };
            Ok(crate::config_handlers::update_proxy_profile(
                State(self.state.clone()),
                AxumPath(id),
                crate::audit::AuditContext::current(),
                Json(request),
            )
            .await?
            .0)
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Delete one proxy profile. Destructive and refused while an account, an NNTP server, an unfinished download or the global proxy setting still points at it."
    )]
    pub async fn delete_proxy_profile(
        &self,
        Parameters(params): Parameters<IdParams>,
    ) -> McpToolResult {
        let result = async {
            let id: rd_core::ProxyProfileId = parse_id(&params.id)?;
            Ok(crate::config_handlers::delete_proxy_profile(
                State(self.state.clone()),
                AxumPath(id),
                crate::audit::AuditContext::current(),
            )
            .await?
            .0)
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "List the configured NNTP servers with their priority, connection limits and traffic quota (limit, action, used bytes, whether it is used up), and busy_connections: the connections carrying an article request right now, shared by every running Usenet file (list_downloads has each file's share). A server that refuses its login is not asked for five minutes, then tried again on one connection; downloads no other server delivers wait with usenet.login_refused. Passwords are never included."
    )]
    pub async fn list_usenet_servers(&self) -> McpToolResult {
        respond(
            crate::usenet_handlers::list_usenet_servers(State(self.state.clone()))
                .await
                .map(|servers| servers.0),
        )
    }

    #[tool(
        description = "Create an NNTP server entry. Metadata only: a server that needs a login is completed in the web UI, because no tool accepts a password. Names are unique: a name another server has is refused with usenet.server_name_taken."
    )]
    pub async fn create_usenet_server(
        &self,
        Parameters(params): Parameters<CreateUsenetServerParams>,
    ) -> McpToolResult {
        let result = async {
            let request = CreateUsenetServerRequest {
                name: params.name,
                host: params.host,
                port: params.port,
                tls: params.tls.unwrap_or(true),
                username: params.username,
                password: None,
                proxy_profile_id: params
                    .proxy_profile_id
                    .as_deref()
                    .map(parse_id)
                    .transpose()?,
                priority: params.priority.unwrap_or(0),
                max_connections: params.max_connections.unwrap_or(8),
                enabled: params.enabled.unwrap_or(true),
            };
            Ok(crate::usenet_handlers::create_usenet_server(
                State(self.state.clone()),
                Json(request),
            )
            .await?
            .1
            .0)
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Change one NNTP server; only the fields you pass are changed. The stored password is kept while host, port and tls stay the same: another of these for a server with a password is refused (credentials.address_changed); change that one in the web UI, where the password is entered again. A name another server has is refused with usenet.server_name_taken."
    )]
    pub async fn update_usenet_server(
        &self,
        Parameters(params): Parameters<UpdateUsenetServerParams>,
    ) -> McpToolResult {
        let result = async {
            let id: rd_core::UsenetServerId = parse_id(&params.id)?;
            let current = self
                .state
                .database
                .list_usenet_servers()
                .await?
                .into_iter()
                .find(|server| server.id == id)
                .ok_or_else(crate::error_codes::usenet_server_not_found)?;
            let cleared = clearing(params.clear.as_ref(), &["username", "proxy_profile_id"])?;
            let drops_username = cleared.iter().any(|name| name == "username");
            let request = UpdateUsenetServerRequest {
                name: params.name.unwrap_or(current.name),
                host: params.host.unwrap_or(current.host),
                port: params.port.unwrap_or(current.port),
                tls: params.tls.unwrap_or(current.tls),
                username: merged(&cleared, "username", params.username, current.username),
                password: None,
                // Dropping the username without dropping the password would leave a pairing the
                // REST handler refuses, so the two go together.
                clear_password: drops_username,
                proxy_profile_id: merged(
                    &cleared,
                    "proxy_profile_id",
                    params
                        .proxy_profile_id
                        .as_deref()
                        .map(parse_id)
                        .transpose()?,
                    current.proxy_profile_id,
                ),
                priority: params.priority.unwrap_or(current.priority),
                max_connections: params.max_connections.unwrap_or(current.max_connections),
                enabled: params.enabled.unwrap_or(current.enabled),
            };
            Ok(crate::usenet_handlers::update_usenet_server(
                State(self.state.clone()),
                AxumPath(id),
                Json(request),
            )
            .await?
            .0)
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Delete one NNTP server and its stored password. Destructive; Usenet downloads then fall back to the remaining servers."
    )]
    pub async fn delete_usenet_server(
        &self,
        Parameters(params): Parameters<IdParams>,
    ) -> McpToolResult {
        let result = async {
            let id: rd_core::UsenetServerId = parse_id(&params.id)?;
            Ok(crate::usenet_handlers::delete_usenet_server(
                State(self.state.clone()),
                AxumPath(id),
            )
            .await?
            .0)
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Set, change or remove the traffic quota of one NNTP server, such as a block account's volume. Once the server has delivered limit_bytes, action applies from the next file: backup (asked only after every other server) or pause (not asked at all); a notification (usenet_quota_reached) goes out. Merges onto the stored quota: only the fields you pass change. reset_on (YYYY-MM-DD) starts the used figure again at zero on that day, once; reset_usage does it now; clear [\"limit_bytes\"] removes the quota."
    )]
    pub async fn set_usenet_server_quota(
        &self,
        Parameters(params): Parameters<SetUsenetQuotaParams>,
    ) -> McpToolResult {
        let result = async {
            let id: rd_core::UsenetServerId = parse_id(&params.id)?;
            let current = self
                .state
                .database
                .list_usenet_servers()
                .await?
                .into_iter()
                .find(|server| server.id == id)
                .ok_or_else(crate::error_codes::usenet_server_not_found)?
                .quota;
            let cleared = clearing(params.clear.as_ref(), &["limit_bytes", "reset_on"])?;
            let reset_on = params
                .reset_on
                .as_deref()
                .map(|day| {
                    day.parse::<rd_core::Date>().map_err(|_| {
                        ApiError::bad_request(
                            "usenet.quota_invalid",
                            "reset_on must be a day written YYYY-MM-DD",
                        )
                    })
                })
                .transpose()?;
            let request = SetUsenetQuotaRequest {
                limit_bytes: merged(
                    &cleared,
                    "limit_bytes",
                    params.limit_bytes,
                    current.as_ref().map(|quota| quota.limit_bytes),
                ),
                action: params.action.map_or_else(
                    || {
                        current
                            .as_ref()
                            .map(|quota| quota.action)
                            .unwrap_or_default()
                    },
                    Into::into,
                ),
                reset_on: merged(
                    &cleared,
                    "reset_on",
                    reset_on,
                    current.as_ref().and_then(|quota| quota.reset_on),
                ),
                reset_usage: params.reset_usage.unwrap_or(false),
            };
            Ok(crate::usenet_handlers::set_usenet_server_quota(
                State(self.state.clone()),
                AxumPath(id),
                Json(request),
            )
            .await?
            .0)
        }
        .await;
        respond(result)
    }
}
