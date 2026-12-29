//! MCP tools for the LinkGrabber: intake, link checks, review and enqueue.

use std::time::Duration;

use rmcp::{handler::server::wrapper::Parameters, tool, tool_router};
use serde::Serialize;

use super::{
    RdMcpServer,
    error::{McpToolResult, api_error, parse_id, parse_ids, respond},
    params::{
        CandidateItem, CheckLinksParams, CollectLinksParams, CollectorPackageItem,
        EnqueueCollectorParams, ListCollectorParams, PackageItem, page_rows, paged, paginate,
    },
};
use crate::{ApiError, dto::CollectorIntakeRequest};

#[derive(Serialize)]
struct CollectLinksResult {
    batch_id: String,
    skipped_excluded: u32,
    crawled_left_out: u32,
    packages: Vec<CollectorPackageItem>,
}

#[derive(Serialize)]
struct CheckLinksResult {
    /// `false` when the timeout elapsed while some links were still being checked.
    settled: bool,
    candidates: Vec<CandidateItem>,
}

#[derive(Serialize)]
struct EnqueueCollectorResult {
    enqueued: Vec<PackageItem>,
    /// Files enqueued without a provider account (a free or direct download attempt).
    free_download_files: u32,
    errors: Vec<EnqueueError>,
}

/// One package that was not enqueued while others were.
#[derive(Serialize)]
struct EnqueueError {
    package_id: String,
    error: String,
    code: String,
}

fn group_packages(
    packages: Vec<rd_core::CollectorPackage>,
    candidates: Vec<rd_core::LinkCandidate>,
) -> Vec<CollectorPackageItem> {
    packages
        .into_iter()
        .map(|package| {
            let members = candidates
                .iter()
                .filter(|candidate| candidate.package_id == Some(package.id))
                .cloned()
                .map(CandidateItem::from)
                .collect();
            CollectorPackageItem::new(package, members)
        })
        .collect()
}

fn is_settled(state: rd_core::LinkCandidateState) -> bool {
    !matches!(
        state,
        rd_core::LinkCandidateState::Checking | rd_core::LinkCandidateState::Resolving
    )
}

#[tool_router(router = collector_router, vis = "pub(crate)")]
impl RdMcpServer {
    #[tool(
        description = "Paste URLs or free text into the LinkGrabber. Links are grouped into packages and checked online automatically (a media playlist becomes one link per video, in a package named after the playlist, a shared folder one link per file, at most 1000 from one address or document: crawled_left_out says how many more it holds); follow up with check_links, then enqueue_collector to start downloading, or pass enqueue (and start_paused) to have the links queued by themselves once checked: the answer comes at once, and only the links that come out online, or unknown because nobody could check them (state unsupported), are queued, each with its package, while offline, failed, duplicate and filter-hidden links, links nothing here downloads (collector.check_no_source) and media links without a format stay in the LinkGrabber for review. This is the right entry point for hoster/one-click links. Links an agent hands in keep to the address rule: one that points at this machine or into the local network is never checked or downloaded and carries collector.check_internal_address. A token without api:queue is answered the addresses shortened to scheme, host and file name."
    )]
    pub async fn collect_links(
        &self,
        Parameters(params): Parameters<CollectLinksParams>,
    ) -> McpToolResult {
        let request = CollectorIntakeRequest {
            text: Some(params.text),
            source: rd_core::IngressSource::Api,
            source_label: Some("mcp".to_owned()),
            package_name: params.package_name,
            password: params.password,
            links: Vec::new(),
            enqueue: params.enqueue,
            start_paused: params.start_paused,
            sent_by_page: false,
        };
        let result = async {
            let response =
                crate::collector_handlers::collector_intake_inner(&self.state, request).await?;
            Ok(CollectLinksResult {
                batch_id: response.batch.id.to_string(),
                skipped_excluded: response.skipped_excluded,
                crawled_left_out: response.crawled_left_out,
                packages: group_packages(response.packages, response.candidates),
            })
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Trigger an online check for collector links and wait briefly for results. Pass candidate_ids or batch_id. Links still in checking state are returned as-is with settled=false; call again to poll. A hoster link is asked of the accounts covering it, then of the hoster itself without an account (setting check_links_at_hoster); state unsupported means unknown: nobody could say whether the file is there, which the download shows, and error_code says why. state error is a check that failed. A link somebody other than the person chose (collect_links, Click'n'Load, the clipboard, the browser extension, a site rule's find) is checked under the address rule: pointing at this machine or into the local network it is not requested and carries collector.check_internal_address. A media page is checked with the link's authentication profile, as its download will be: a matching cookie profile unless the link is set to none or pinned to another; a page shown only to a signed-in session without one carries media.ytdlp_signin_required."
    )]
    pub async fn check_links(
        &self,
        Parameters(params): Parameters<CheckLinksParams>,
    ) -> McpToolResult {
        let wait = Duration::from_secs(u64::from(params.wait_seconds.unwrap_or(10).min(30)));
        let result: Result<CheckLinksResult, ApiError> = async {
            let target_ids: Vec<rd_core::CandidateId> =
                match (&params.candidate_ids, &params.batch_id) {
                    (Some(ids), _) if !ids.is_empty() => {
                        // As many as `POST /collector/candidates/check` takes (RD-1560-09).
                        rd_api_core::list_bounds::validate_bulk(ids.len())?;
                        let ids = parse_ids(ids)?;
                        self.state.intake.link_check.check(ids.clone()).await;
                        ids
                    }
                    (_, Some(batch_id)) => {
                        let batch_id: rd_core::BatchId = parse_id(batch_id)?;
                        self.state.intake.link_check.check_batch(batch_id).await;
                        self.state
                            .database
                            .batch_candidates(batch_id)
                            .await?
                            .into_iter()
                            .map(|candidate| candidate.id)
                            .collect()
                    }
                    _ => {
                        return Err(ApiError::bad_request(
                            "collector.check_target_missing",
                            "Provide candidate_ids or batch_id",
                        ));
                    }
                };
            let deadline = tokio::time::Instant::now() + wait;
            loop {
                // Only these links, every half second: the whole LinkGrabber was read here
                // before, up to sixty times a call (RD-1560-15).
                let candidates = self.state.database.candidates_by_ids(&target_ids).await?;
                let settled = candidates
                    .iter()
                    .all(|candidate| is_settled(candidate.state) && candidate.checked_at.is_some());
                if settled || tokio::time::Instant::now() >= deadline {
                    return Ok(CheckLinksResult {
                        settled,
                        candidates: candidates.into_iter().map(CandidateItem::from).collect(),
                    });
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "List LinkGrabber packages with their analyzed links (state, file name, size), paginated over packages."
    )]
    pub async fn list_collector(
        &self,
        Parameters(params): Parameters<ListCollectorParams>,
    ) -> McpToolResult {
        let batch_id = match params
            .batch_id
            .as_deref()
            .map(parse_id::<rd_core::BatchId>)
            .transpose()
        {
            Ok(id) => id,
            Err(error) => return Ok(api_error(error)),
        };
        let result = async {
            let page = match batch_id {
                // The whole list is cut in the database, as the route cuts it (RD-1560-15).
                None => {
                    let (offset, limit) = page_rows(params.limit, params.offset);
                    let (packages, total) = self
                        .state
                        .database
                        .collector_packages_page(offset, Some(limit))
                        .await?;
                    paged(packages, total, offset, |package| package)
                }
                Some(batch_id) => {
                    let mut packages = self.state.database.list_collector_packages().await?;
                    packages.retain(|package| package.batch_id == batch_id);
                    paginate(packages, params.limit, params.offset, |package| package)
                }
            };
            // The links of this page's packages and no others.
            let ids: Vec<_> = page.items.iter().map(|package| package.id).collect();
            let candidates = self.state.database.candidates_of_packages(&ids).await?;
            Ok::<_, ApiError>(super::params::PagedList {
                items: group_packages(page.items, candidates),
                total: page.total,
                truncated: page.truncated,
            })
        }
        .await;
        respond(result)
    }

    #[tool(
        description = "Move collector packages into the download list and start them (or create them paused). Answers enqueued (the created download packages), free_download_files (files queued without a provider account, a free or direct attempt) and errors (package_id, error and stable code of each package that failed while others went in). When none could be enqueued the call fails with the first package's own code, as POST /api/v1/collector/packages/enqueue does."
    )]
    pub async fn enqueue_collector(
        &self,
        Parameters(params): Parameters<EnqueueCollectorParams>,
    ) -> McpToolResult {
        let result = async {
            let ids: Vec<rd_core::CollectorPackageId> = parse_ids(&params.package_ids)?;
            // The route's loop, not a copy of it: the same count of free files, and when nothing
            // was enqueued the first package's own error rather than a generic one (RD-1560-15).
            let outcome = crate::collector_handlers::enqueue_packages_inner(
                &self.state,
                ids,
                params.start_paused.unwrap_or(false),
                None,
            )
            .await?;
            Ok::<_, ApiError>(EnqueueCollectorResult {
                enqueued: outcome.created.into_iter().map(PackageItem::from).collect(),
                free_download_files: outcome.free_download_files,
                errors: outcome
                    .failures
                    .into_iter()
                    .map(|(id, error)| EnqueueError {
                        package_id: id.to_string(),
                        error: error.message().to_owned(),
                        code: error.code().to_owned(),
                    })
                    .collect(),
            })
        }
        .await;
        respond(result)
    }
}
