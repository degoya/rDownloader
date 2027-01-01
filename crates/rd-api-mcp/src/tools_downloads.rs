//! MCP tools operating on the download list and packages.

use axum::extract::State;
use rd_api_core::extract::{Json, Path};
use rmcp::{handler::server::wrapper::Parameters, tool, tool_router};
use serde::Serialize;

use super::{
    RdMcpServer,
    error::{McpToolResult, api_error, json_result, parse_id, parse_ids, respond},
    mask::caller,
    params::{
        AddDownloadsParams, ControlDownloadsParams, DeletePackagesParams, DownloadItem,
        GetDownloadParams, ListDownloadsParams, ListPackagesParams, PackageItem, page_rows, paged,
        paginate,
    },
};
use crate::dto::CreateDownloadRequest;

#[derive(Serialize)]
struct AddedDownload {
    url: String,
    download: DownloadItem,
}

#[derive(Serialize)]
struct FailedDownload {
    url: String,
    error: String,
    code: String,
}

#[derive(Serialize)]
struct AddDownloadsResult {
    created: Vec<AddedDownload>,
    failed: Vec<FailedDownload>,
}

#[tool_router(router = downloads_router, vis = "pub(crate)")]
impl RdMcpServer {
    #[tool(
        description = "Add direct HTTP(S) or magnet downloads to the queue. With start_paused they are created paused -- the scheduler never starts them -- and wait for control_downloads resume. For hoster/one-click links (rapidgator, keep2share, ...) use collect_links + enqueue_collector instead, so accounts and link checks apply. An address an agent hands in never reaches this machine or the local network: a literal loopback, private or link-local address fails with mirror.internal_address, and a name that resolves there fails the same way when the transfer starts. Send an idempotency_key to be able to repeat the call after a lost answer: for an hour the same key with the same arguments answers the downloads it created instead of creating them again, and with other arguments it fails with request.idempotency_key_reused. A token without api:queue is answered the addresses shortened to scheme, host and file name."
    )]
    pub async fn add_downloads(
        &self,
        Parameters(params): Parameters<AddDownloadsParams>,
    ) -> McpToolResult {
        if params.urls.is_empty() || params.urls.len() > 50 {
            return Ok(api_error(crate::error_codes::bulk_range(50)));
        }
        let category_id = match params.category_id.as_deref().map(parse_id).transpose() {
            Ok(id) => id,
            Err(error) => return Ok(api_error(error)),
        };
        let account_id = match params.account_id.as_deref().map(parse_id).transpose() {
            Ok(id) => id,
            Err(error) => return Ok(api_error(error)),
        };
        let caller = crate::audit::AuditContext::current().actor;
        let key = match params
            .idempotency_key
            .as_deref()
            .map(|key| rd_api_core::idempotency::IdempotencyKey::new(&caller, key))
            .transpose()
        {
            Ok(key) => key,
            Err(error) => return Ok(api_error(error)),
        };
        let start_paused = params.start_paused.unwrap_or(false);
        let mut created = Vec::new();
        let mut failed = Vec::new();
        for (number, url) in params.urls.into_iter().enumerate() {
            let request = CreateDownloadRequest {
                url: url.clone(),
                package_name: params.package_name.clone(),
                file_name: None,
                category_id,
                account_id,
                proxy_profile_id: None,
                priority: params.priority.map(Into::into),
                // Written paused in the same row write; pausing afterwards left the scheduler
                // a moment to start the file first (API-09).
                paused: start_paused,
            };
            // Each address has its own part of the key, so a call that got halfway is completed
            // by its repeat.
            let part = key.as_ref().map(|key| key.part(number));
            match crate::download_handlers::create_download_once(
                &self.state,
                part,
                request,
                Some(false),
            )
            .await
            {
                Ok(file) => created.push(AddedDownload {
                    url,
                    download: file.into(),
                }),
                Err(error) => failed.push(FailedDownload {
                    url,
                    error: error.message().to_owned(),
                    code: error.code().to_owned(),
                }),
            }
        }
        json_result(&AddDownloadsResult { created, failed })
    }

    #[tool(
        description = "List downloads with optional state/package/name filters, paginated. name_contains matches the file name or the package name, like the web UI's search; one with a {{password}} marker only for a token with api:queue. Poll this or get_status_summary to observe progress. A failed row's error says why; get_download has its stable code and params. A queued row with waiting_for_host is held back because that host has no free connection (per-host connection limit, max_connections_per_host); it takes no parallel-download place meanwhile, and a file of another host starts instead. A hoster link takes its account at each start, not when it was added: the hoster's own account first, then the multihoster accounts in the account list's order; an account that hit its limit for that hoster (codes ending .limit_reached, .host_unavailable, .temporarily_unavailable, .host_unsupported) is skipped for that hoster until its wait ends, and a file that hit it moves to the next account at once without spending a retry; an account named by hand in add_download keeps it. A queued row with waiting_for_accounts {host, until} is held back because every account that covers its hoster is at its limit; it starts when the first is free again. A paused row with paused_for_reconnect true was stopped by a running reconnect, which resumes it by itself; pause it to keep it stopped. A running Usenet row carries connections: the NNTP connections working for that file right now. Files share the servers' connections (list_usenet_servers has each server's busy_connections), so two files on a server with 10 typically hold about 5 each. A running row with slow_reason became far slower than it was: hoster means the hoster sends slowly, drive means the drive writes slowly; no slow_reason means nothing was measured, not that the file is fast. A token without api:queue reads an address shortened to scheme, host and file name."
    )]
    pub async fn list_downloads(
        &self,
        Parameters(params): Parameters<ListDownloadsParams>,
    ) -> McpToolResult {
        let package_id = match params.package_id.as_deref().map(parse_id).transpose() {
            Ok(id) => id,
            Err(error) => return Ok(api_error(error)),
        };
        let result = async {
            let needle = params
                .name_contains
                .as_deref()
                .map(str::to_lowercase)
                .filter(|needle| !needle.is_empty());
            // As the route's search: a marked name is found by who reads passwords (RD-1640-03).
            let marked = caller().reads_archive_passwords();
            let finds = |name: &str, needle: &str| {
                name.to_lowercase().contains(needle)
                    && (marked || !rd_core::may_hold_password_marker(name))
            };
            let host_waits = self.state.scheduler.host_waits().await;
            let account_waits = self.state.scheduler.account_waits();
            let live = self.state.scheduler.live_connections();
            let held = self.state.scheduler.reconnect_paused().await;
            let slow = self.state.scheduler.slow_reasons();
            let project = |file: rd_core::DownloadFile| {
                // The last dispatch pass's word, for a row that is still queued.
                let queued = file.state == rd_core::DownloadState::Queued;
                let waiting_for_host = queued.then(|| host_waits.get(&file.id).cloned()).flatten();
                let waiting_for_accounts = queued
                    .then(|| account_waits.get(&file.id))
                    .flatten()
                    .map(|wait| crate::params::AccountWaitItem {
                        host: wait.host.clone(),
                        until: wait.until,
                    });
                DownloadItem {
                    waiting_for_host,
                    waiting_for_accounts,
                    paused_for_reconnect: file.state == rd_core::DownloadState::Paused
                        && held.contains(&file.id),
                    connections: live.files.get(&file.id).copied(),
                    slow_reason: (file.state == rd_core::DownloadState::Downloading)
                        .then(|| slow.get(&file.id).copied())
                        .flatten()
                        .map(Into::into),
                    ..DownloadItem::from(file)
                }
            };
            if params.state.is_none() && package_id.is_none() && needle.is_none() {
                // Nothing to filter: cut by the database, as `GET /api/v1/downloads` cuts it
                // (RD-1560-15).
                let (offset, limit) = page_rows(params.limit, params.offset);
                let (rows, total) = self
                    .state
                    .database
                    .downloads_page(offset, Some(limit))
                    .await?;
                return Ok(paged(rows, total, offset, project));
            }
            // One package's files are read alone; only a filter over the whole list reads it.
            let mut rows = match package_id {
                Some(package_id) => {
                    self.state
                        .database
                        .downloads_for_package(package_id)
                        .await?
                }
                None => self.state.database.list_downloads().await?,
            };
            // A name that is a piece of an address is told as the host and found by nobody else
            // than who reads it (RD-1650-28).
            let mut pieces = rd_core::AddressNames::default();
            if !marked && needle.is_some() {
                for file in &rows {
                    let (id, package) = (file.id.to_string(), file.package_id.to_string());
                    pieces.learn(&id, file.source.as_str());
                    pieces.learn(&package, file.source.as_str());
                }
            }
            if let Some(filter) = params.state {
                rows.retain(|file| filter.matches(file.state));
            }
            if let Some(needle) = needle {
                let packages: std::collections::HashSet<rd_core::PackageId> = self
                    .state
                    .database
                    .list_packages()
                    .await?
                    .into_iter()
                    .filter(|package| {
                        finds(&package.name, &needle)
                            && pieces
                                .host_for(&package.id.to_string(), &package.name)
                                .is_none()
                    })
                    .map(|package| package.id)
                    .collect();
                rows.retain(|file| {
                    packages.contains(&file.package_id)
                        || (finds(&file.file_name, &needle)
                            && pieces
                                .host_for(&file.id.to_string(), &file.file_name)
                                .is_none())
                });
            }
            Ok(paginate(rows, params.limit, params.offset, project))
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Full detail of one download file, including source URL and checksums. last_error carries a failure's stable code and params - e.g. usenet.job_hopeless with missing_blocks and available_blocks for a Usenet download given up as beyond repair (switched by fail_hopeless_jobs in the settings). A token without api:queue reads an address shortened to scheme, host and file name."
    )]
    pub async fn get_download(
        &self,
        Parameters(params): Parameters<GetDownloadParams>,
    ) -> McpToolResult {
        respond(
            rd_api_queue::single_reads::get_download(State(self.state.clone()), Path(params.id))
                .await
                .map(|Json(file)| file),
        )
    }

    #[tool(
        description = "The mirrors of one download that came from a Metalink file, in the order they are tried: address (redacted), priority, location, whether each is ready, backing off or isolated after wrong bytes, and how many bytes each delivered. Empty for a download with a single address. A token without api:queue reads an address shortened to scheme, host and file name."
    )]
    pub async fn get_download_sources(
        &self,
        Parameters(params): Parameters<GetDownloadParams>,
    ) -> McpToolResult {
        let id = match parse_id::<rd_core::DownloadId>(&params.id) {
            Ok(id) => id,
            Err(error) => return Ok(api_error(error)),
        };
        respond(
            crate::download_sources::list_download_sources(
                axum::extract::State(self.state.clone()),
                Path(id),
            )
            .await
            .map(|Json(sources)| sources),
        )
    }

    #[tool(
        description = "Pause, resume, cancel, remove or reset downloads, by id (bulk, 1-500 ids) or by state: with states instead of ids it acts on every download in those state groups, optionally only of package_id -- e.g. action reset, states [failed, blocked] starts every stuck file over, action pause with states [queued, active] pauses the whole queue in one step. pause, resume and remove take many files in one database write. remove deletes the list entry; active files are cancelled first, and a finished file takes the mirrors nobody needs any more with it (those of its group that wait, failed, were cancelled or were given up), which affected does not count."
    )]
    pub async fn control_downloads(
        &self,
        Parameters(params): Parameters<ControlDownloadsParams>,
    ) -> McpToolResult {
        let ids = match parse_ids(&params.ids) {
            Ok(ids) => ids,
            Err(error) => return Ok(api_error(error)),
        };
        let filter = match control_filter(&params) {
            Ok(filter) => filter,
            Err(error) => return Ok(api_error(error)),
        };
        respond(
            crate::download_handlers::apply_download_action_to(
                &self.state,
                params.action.into(),
                ids,
                filter,
            )
            .await,
        )
    }

    #[tool(
        description = "Queue overview: per-state counts of files, byte totals, remaining bytes, the queue's current transfer rate and the seconds it still needs at that rate, and free storage space. overview counts the same queue by package (each once: active before queued before paused before blocked before failed before seeding before completed) and by file, and gives the bytes that are to be fetched: total_bytes is committed_bytes plus remaining_bytes, without the files held back (held_back_files: mirrors standing by, recovery volumes not needed yet); it is null while a size is unknown. The rate and the remaining time are absent when no honest figure exists."
    )]
    pub async fn get_status_summary(&self) -> McpToolResult {
        respond(crate::download_handlers::summarize_downloads(&self.state).await)
    }

    #[tool(
        description = "List download packages (folders grouping files), paginated. Each carries its priority and priority_chosen: true when somebody chose the priority, false when it is inherited from the category's default priority (normal without one) and follows the package into another category. extraction_result is success, failed, not_unpacked or null when there was nothing to unpack; not_unpacked beside the state completed means no unpack program (unrar or 7-Zip) was found: the package is not finished, its archives are kept, and extract_packages finishes it once the program is there."
    )]
    pub async fn list_packages(
        &self,
        Parameters(params): Parameters<ListPackagesParams>,
    ) -> McpToolResult {
        let result = async {
            // Cut by the database, as `GET /api/v1/packages` cuts it (RD-1560-15).
            let (offset, limit) = page_rows(params.limit, params.offset);
            let (rows, total) = self
                .state
                .database
                .packages_page(offset, Some(limit))
                .await?;
            Ok(paged(rows, total, offset, PackageItem::from))
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Remove whole packages including every file entry from the download list (1-500 ids). Finished files stay in the destination folder unless delete_files is set, which deletes every file of the packages from disk, finished and seeding ones included; a file that never finished loses only what it wrote, and nothing outside the package's folder or another package's file goes (extracted contents stay). delete_files is irreversible, so it asks first: a call with delete_files but without a `confirmation` code deletes nothing and answers with a question for the person and a code; call again with confirmed=true and that code only after the person agreed. A package that is still running, waiting, seeding or being post-processed refuses the whole call before anything is removed, unless force is set, in which case its files are cancelled and their incomplete data deleted."
    )]
    pub async fn delete_packages(
        &self,
        Parameters(params): Parameters<DeletePackagesParams>,
    ) -> McpToolResult {
        let ids = match parse_ids(&params.ids) {
            Ok(ids) => ids,
            Err(error) => return Ok(api_error(error)),
        };
        if let Err(error) = rd_api_core::list_bounds::validate_bulk(ids.len()) {
            return Ok(api_error(error));
        }
        let delete_files = params.delete_files.unwrap_or(false);
        // Finished files leaving the disk is the loss RD-1190-21 guards against: an instruction
        // hidden in a page must not be able to bring it about in one call (RD-1530-02).
        if delete_files
            && let Some(question) = self.ask_first(
                "delete_packages",
                params.confirmation.as_deref(),
                "Delete the chosen packages and every one of their files from disk, finished and seeding ones included.",
            )
        {
            return question;
        }
        let result = async {
            let removed = crate::package_handlers::remove_packages_with_files(
                &self.state,
                ids,
                params.force.unwrap_or(false),
                delete_files,
            )
            .await?;
            Ok(serde_json::json!({ "removed_packages": removed }))
        }
        .await;
        respond(result)
    }
}

/// The state filter of `control_downloads`, or `None` when it names its files by id.
fn control_filter(
    params: &ControlDownloadsParams,
) -> Result<Option<crate::dto::DownloadBulkFilter>, crate::ApiError> {
    if params.states.is_empty() && params.package_id.is_none() {
        return Ok(None);
    }
    let package_id = params.package_id.as_deref().map(parse_id).transpose()?;
    let mut states = Vec::new();
    for group in &params.states {
        states.extend_from_slice(group.states());
    }
    Ok(Some(crate::dto::DownloadBulkFilter { states, package_id }))
}
