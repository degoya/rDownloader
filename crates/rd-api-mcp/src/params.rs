//! Parameter structs and compact output projections for the MCP tools.
//!
//! Lists are always projected and paginated so tool results stay readable for
//! an LLM client; raw domain rows are never dumped wholesale.

use rd_core::Timestamp;
use rmcp::schemars;
use serde::{Deserialize, Serialize};

pub(crate) const DEFAULT_LIMIT: usize = 50;
pub(crate) const MAX_LIMIT: usize = 200;

/// A window into a larger list plus enough metadata to page further.
#[derive(Serialize)]
pub(crate) struct PagedList<T: Serialize> {
    pub items: Vec<T>,
    /// Matching items before `limit`/`offset` were applied.
    pub total: usize,
    /// `true` when more items exist beyond this window.
    pub truncated: bool,
}

/// Applies offset/limit to an already filtered list and projects each row.
pub(crate) fn paginate<T, U: Serialize>(
    rows: Vec<T>,
    limit: Option<u32>,
    offset: Option<u32>,
    project: impl Fn(T) -> U,
) -> PagedList<U> {
    let total = rows.len();
    let offset = offset.unwrap_or(0) as usize;
    let limit = (limit.unwrap_or(DEFAULT_LIMIT as u32) as usize).clamp(1, MAX_LIMIT);
    let items: Vec<U> = rows
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(project)
        .collect();
    let truncated = offset + items.len() < total;
    PagedList {
        items,
        total,
        truncated,
    }
}

/// The rows `limit`/`offset` ask for, as a store's `*_page` reader takes them: `(offset, limit)`,
/// with [`paginate`]'s default and bounds. An unfiltered list is cut by the database, as its
/// route cuts it, instead of read whole and cut here (RD-1560-15).
pub(crate) fn page_rows(limit: Option<u32>, offset: Option<u32>) -> (u64, u64) {
    let limit = (limit.unwrap_or(DEFAULT_LIMIT as u32) as usize).clamp(1, MAX_LIMIT);
    (u64::from(offset.unwrap_or(0)), limit as u64)
}

/// A page a store reader cut, with the total it counted, projected as [`paginate`] projects.
pub(crate) fn paged<T, U: Serialize>(
    rows: Vec<T>,
    total: u64,
    offset: u64,
    project: impl Fn(T) -> U,
) -> PagedList<U> {
    let items: Vec<U> = rows.into_iter().map(project).collect();
    let total = usize::try_from(total).unwrap_or(usize::MAX);
    let offset = usize::try_from(offset).unwrap_or(usize::MAX);
    PagedList {
        truncated: offset.saturating_add(items.len()) < total,
        items,
        total,
    }
}

#[derive(Clone, Copy, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PriorityParam {
    Low,
    Normal,
    High,
}

impl From<PriorityParam> for rd_core::DownloadPriority {
    fn from(value: PriorityParam) -> Self {
        match value {
            PriorityParam::Low => Self::Low,
            PriorityParam::Normal => Self::Normal,
            PriorityParam::High => Self::High,
        }
    }
}

#[derive(Clone, Copy, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DownloadActionParam {
    Pause,
    Resume,
    Cancel,
    /// Cancels an active file first, then removes it from the list.
    Remove,
    /// Discards partial data and checkpoints and downloads the file again from the start. A
    /// finished file is kept, so the new attempt lands beside it under a free name.
    Reset,
    /// Like `reset`, and deletes the finished file as well. Irreversible.
    ResetDeleteFiles,
}

impl From<DownloadActionParam> for crate::dto::DownloadBulkAction {
    fn from(value: DownloadActionParam) -> Self {
        match value {
            DownloadActionParam::Pause => Self::Pause,
            DownloadActionParam::Resume => Self::Resume,
            DownloadActionParam::Cancel => Self::Cancel,
            DownloadActionParam::Remove => Self::Remove,
            DownloadActionParam::Reset => Self::Reset,
            DownloadActionParam::ResetDeleteFiles => Self::ResetDeleteFiles,
        }
    }
}

/// Groups download states the same way the status summary does.
#[derive(Clone, Copy, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StateFilter {
    Queued,
    Active,
    Paused,
    Blocked,
    Failed,
    /// A finished torrent still uploading to peers; the web UI's Seeding filter (RD-190-21).
    Seeding,
    Completed,
}

impl StateFilter {
    pub(crate) fn matches(self, state: rd_core::DownloadState) -> bool {
        self.states().contains(&state)
    }

    /// The states behind the group; `control_downloads` acts on exactly these (RD-1190-15).
    pub(crate) fn states(self) -> &'static [rd_core::DownloadState] {
        use rd_core::DownloadState as S;
        match self {
            Self::Queued => &[S::Queued, S::RetryWait],
            Self::Active => &[
                S::Resolving,
                S::Downloading,
                S::Verifying,
                S::Repairing,
                S::Extracting,
            ],
            Self::Paused => &[S::Paused],
            Self::Blocked => &[S::Blocked],
            Self::Failed => &[S::Failed, S::Cancelled],
            Self::Seeding => &[S::Seeding],
            Self::Completed => &[S::Completed],
        }
    }
}

#[derive(Clone, Copy, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ConfigSection {
    Categories,
    StorageRoots,
    /// The provider accounts in list order, each with its `sort_order`: the order the
    /// multihosters covering a hoster are offered its links in (`set_account_order`).
    Accounts,
    ProxyProfiles,
    Providers,
    Plugins,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct AddDownloadsParams {
    /// Direct HTTP(S) or magnet URLs (1-50). For hoster links use collect_links instead.
    pub urls: Vec<String>,
    /// Package (folder) name shared by all added files, at most 200 characters
    /// (package.name_length, as a rename); derived from the URL when omitted or blank.
    pub package_name: Option<String>,
    /// Target category id; the default storage root is used when omitted.
    pub category_id: Option<String>,
    /// Provider account id to download with, kept at every start; when omitted, each start
    /// takes the first account that covers the hoster and is not at its limit for it.
    pub account_id: Option<String>,
    pub priority: Option<PriorityParam>,
    /// Create the downloads in paused state instead of starting immediately.
    pub start_paused: Option<bool>,
    /// 1-128 visible ASCII characters, e.g. a UUID: repeating the call with the same key and the
    /// same arguments creates nothing twice.
    pub idempotency_key: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct ListDownloadsParams {
    /// Filter by state group.
    pub state: Option<StateFilter>,
    /// Only files belonging to this package id.
    pub package_id: Option<String>,
    /// Case-insensitive substring match on the file name or on its package's name; a package
    /// that matches keeps all its files, as the web UI's search does.
    pub name_contains: Option<String>,
    /// Page size (default 50, max 200).
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct GetDownloadParams {
    pub id: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct ControlDownloadsParams {
    pub action: DownloadActionParam,
    /// Download ids to act on (1-500). `remove` on active files can take a few seconds each.
    /// Leave empty when `states` names the files instead.
    #[serde(default)]
    pub ids: Vec<String>,
    /// Instead of ids: every download in one of these state groups (the groups of
    /// list_downloads' state filter), without the 500 limit (RD-1190-15).
    #[serde(default)]
    pub states: Vec<StateFilter>,
    /// With `states`: only the downloads of this package.
    pub package_id: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct ListPackagesParams {
    /// Page size (default 50, max 200).
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct DeletePackagesParams {
    /// Package ids to remove from the download list with all their file entries (1-500).
    pub ids: Vec<String>,
    /// Cancel files that are still running and remove the package anyway. Without this a
    /// package that is still working is refused instead of being thrown away.
    #[serde(default)]
    pub force: Option<bool>,
    /// Also delete every file of the packages from disk, finished and seeding ones included.
    /// Without this (the default) finished files stay in the destination folder and only
    /// incomplete data is deleted. Extracted contents stay either way. Irreversible, so it
    /// asks first (RD-1190-21): see `confirmation`.
    #[serde(default)]
    pub delete_files: Option<bool>,
    /// With `delete_files`: the code from this tool's own question, once the person agreed.
    /// Without it such a call deletes nothing and answers with the question. Not needed without
    /// `delete_files`.
    #[serde(default)]
    pub confirmation: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct CollectLinksParams {
    /// Free text or URLs; every HTTP(S)/magnet link found is analyzed by the LinkGrabber. At most
    /// 10000 links per call (collector.too_many_links).
    pub text: String,
    /// Explicit package name keeping all links together, at most 200 characters
    /// (package.name_length, as a rename).
    pub package_name: Option<String>,
    /// Archive password announced with the links: one line of at most 1024 characters
    /// (package.password_length).
    pub password: Option<String>,
    /// Queue the links once their check is done, as the REST intake's `enqueue` does: only the
    /// ones that come out online or unknown (state unsupported), each with its package; offline,
    /// failed, duplicate, filter-hidden links, those with collector.check_no_source and media
    /// links without a format stay in the LinkGrabber for review.
    /// Default false.
    #[serde(default)]
    pub enqueue: bool,
    /// With enqueue: the queued packages start paused. Default false.
    #[serde(default)]
    pub start_paused: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct CheckLinksParams {
    /// Candidate ids to check, at most 500 (request.bulk_range); alternatively pass batch_id to
    /// check a whole batch.
    pub candidate_ids: Option<Vec<String>>,
    /// Check every open candidate of this collector batch.
    pub batch_id: Option<String>,
    /// How long to wait for results before returning a snapshot (default 10, max 30).
    pub wait_seconds: Option<u32>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct ListCollectorParams {
    /// Only packages from this batch id.
    pub batch_id: Option<String>,
    /// Page size over collector packages (default 50, max 200).
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct EnqueueCollectorParams {
    /// Collector package ids to move into the download list (1-500).
    pub package_ids: Vec<String>,
    /// Create the downloads paused instead of starting immediately.
    pub start_paused: Option<bool>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct ListAutomationsParams {
    /// Include the run history of each automation, newest first.
    pub with_runs: Option<bool>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct ToggleAutomationParams {
    /// Automation id.
    pub id: String,
    /// Whether the automation should start new runs.
    pub enabled: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct GetSettingsParams {
    /// Optional projection: return only these top-level settings keys.
    pub keys: Option<Vec<String>>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct UpdateSettingsParams {
    /// Partial settings object; unknown top-level keys are rejected. The merged
    /// result is validated and applied live.
    pub patch: serde_json::Map<String, serde_json::Value>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub(crate) struct ListConfigurationParams {
    pub section: ConfigSection,
}

/// Compact projection of one download file.
#[derive(Serialize)]
pub(crate) struct DownloadItem {
    pub id: String,
    pub package_id: String,
    pub file_name: String,
    pub state: rd_core::DownloadState,
    /// Percentage 0-100 when the total size is known.
    pub progress_percent: Option<u8>,
    pub total_bytes: Option<u64>,
    pub committed_bytes: u64,
    pub retry_count: u32,
    pub error: Option<String>,
    pub updated_at: Timestamp,
    /// A queued file held back because this host has no free connection (RD-1130-02).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_for_host: Option<String>,
    /// A queued file held back because every account that covers its hoster is at its limit
    /// for it (RD-1540-01): the hoster and when the first account is free again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_for_accounts: Option<AccountWaitItem>,
    /// A paused file a running reconnect holds and resumes itself (RD-1640-08).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub paused_for_reconnect: bool,
    /// NNTP connections working for a running Usenet file right now (RD-1270-21).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connections: Option<u32>,
    /// Why a running file is slow, only where it is measured (RD-1710-02).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slow_reason: Option<rd_api_core::dto::SlowTransferReason>,
}

impl From<rd_core::DownloadFile> for DownloadItem {
    fn from(file: rd_core::DownloadFile) -> Self {
        let total = file.total_bytes.map(rd_core::ByteCount::get);
        let committed = file.committed_bytes.get();
        let progress_percent = total.filter(|total| *total > 0).map(|total| {
            u8::try_from(committed.saturating_mul(100) / total)
                .unwrap_or(100)
                .min(100)
        });
        Self {
            id: file.id.to_string(),
            package_id: file.package_id.to_string(),
            file_name: file.file_name,
            state: file.state,
            progress_percent,
            total_bytes: total,
            committed_bytes: committed,
            retry_count: file.retry_count,
            error: file.last_error.map(|failure| failure.message),
            updated_at: file.updated_at,
            waiting_for_host: None,
            waiting_for_accounts: None,
            paused_for_reconnect: false,
            connections: None,
            slow_reason: None,
        }
    }
}

/// Why a queued file waits for an account of its hoster (RD-1540-01).
#[derive(Serialize)]
pub(crate) struct AccountWaitItem {
    pub host: String,
    pub until: Timestamp,
}

/// Compact projection of one download package.
#[derive(Serialize)]
pub(crate) struct PackageItem {
    pub id: String,
    pub name: String,
    pub state: rd_core::PackageState,
    /// `not_unpacked` beside `completed`: its archives wait for an unpack program (RD-1650-25).
    pub extraction_result: Option<rd_core::ExtractionResult>,
    pub destination: String,
    pub category_id: Option<String>,
    pub priority: rd_core::DownloadPriority,
    /// `false` while the priority is the category's default (RD-1590-06).
    pub priority_chosen: bool,
    pub kind: rd_core::DownloadKind,
}

impl From<rd_core::DownloadPackage> for PackageItem {
    fn from(package: rd_core::DownloadPackage) -> Self {
        Self {
            id: package.id.to_string(),
            name: package.name,
            state: package.state,
            extraction_result: package.extraction_result,
            destination: package.destination,
            category_id: package.category_id.map(|id| id.to_string()),
            priority: package.priority,
            priority_chosen: package.priority_chosen,
            kind: package.kind,
        }
    }
}

/// Compact projection of one LinkGrabber candidate.
#[derive(Serialize)]
pub(crate) struct CandidateItem {
    pub id: String,
    pub package_id: Option<String>,
    pub url: String,
    pub state: rd_core::LinkCandidateState,
    pub file_name: Option<String>,
    pub size_bytes: Option<u64>,
    pub provider: Option<String>,
    pub error: Option<String>,
}

impl From<rd_core::LinkCandidate> for CandidateItem {
    fn from(candidate: rd_core::LinkCandidate) -> Self {
        Self {
            id: candidate.id.to_string(),
            package_id: candidate.package_id.map(|id| id.to_string()),
            url: candidate.url.to_string(),
            state: candidate.state,
            file_name: candidate.file_name,
            size_bytes: candidate.size.map(rd_core::ByteCount::get),
            provider: candidate.provider,
            error: candidate.error,
        }
    }
}

/// A collector package together with its candidate links.
#[derive(Serialize)]
pub(crate) struct CollectorPackageItem {
    pub id: String,
    pub batch_id: String,
    pub name: String,
    pub category_id: Option<String>,
    pub priority: rd_core::DownloadPriority,
    /// Whether the priority was chosen; only then does it stand against the category's default
    /// once the package is queued (RD-1590-06).
    pub priority_chosen: bool,
    pub has_password: bool,
    pub candidates: Vec<CandidateItem>,
}

impl CollectorPackageItem {
    pub(crate) fn new(package: rd_core::CollectorPackage, candidates: Vec<CandidateItem>) -> Self {
        Self {
            id: package.id.to_string(),
            batch_id: package.batch_id.to_string(),
            name: package.name,
            category_id: package.category_id.map(|id| id.to_string()),
            priority: package.priority,
            priority_chosen: package.priority_chosen,
            has_password: package.has_password,
            candidates,
        }
    }
}
