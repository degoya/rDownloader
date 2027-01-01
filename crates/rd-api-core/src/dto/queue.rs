//! The download queue: direct downloads, list paging, summaries and rates, packages and files.

use super::*;

/// Direct URL queue request.
// `Serialize` is what its `Idempotency-Key` fingerprint is taken from.
#[derive(Deserialize, Serialize, ToSchema)]
pub struct CreateDownloadRequest {
    #[schema(format = "uri")]
    pub url: String,
    pub package_name: Option<String>,
    pub file_name: Option<String>,
    pub category_id: Option<rd_core::CategoryId>,
    pub account_id: Option<rd_core::AccountId>,
    pub proxy_profile_id: Option<rd_core::ProxyProfileId>,
    pub priority: Option<rd_core::DownloadPriority>,
    /// Create the download paused instead of queued (API-09). The row is written in that
    /// state, so the scheduler never gets the chance to start it first; resume it as any
    /// other paused download. Absent means `false`.
    #[serde(default)]
    pub paused: bool,
}

/// The optional page window of a growing list (API-15): downloads, packages, LinkGrabber
/// batches, links and packages, NZB imports.
///
/// Without either parameter the list comes back whole and unchanged. With one, the answer is
/// the same array cut from the list's own order, and the `X-Total-Count` header names the
/// length of the whole list; an offset past the end is an empty page. A `limit` outside
/// 1 to [`crate::list_bounds::MAX_PAGE_LIMIT`], or a value that is no number, is refused as
/// `request.page_limit` (read by [`crate::list_bounds::Page`]) rather than clamped, so a client never mistakes a shortened page for the end of the list. The rows are
/// still read whole and sliced in the handler: the answer is bounded, the load is not.
#[derive(Clone, Copy, Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PageQuery {
    /// Rows to return at most, 1 to 1000. With `limit` or `offset` set the answer carries
    /// `X-Total-Count`.
    #[param(minimum = 1, maximum = 1000)]
    pub limit: Option<u32>,
    /// Rows to skip first; alone it returns everything after them.
    pub offset: Option<u32>,
}

/// Aggregated queue counters shown below the download list.
#[derive(Serialize, ToSchema)]
pub struct DownloadSummaryResponse {
    pub queued: u32,
    pub active: u32,
    pub paused: u32,
    pub blocked: u32,
    pub failed: u32,
    pub completed: u32,
    pub total_bytes: rd_core::ByteCount,
    pub committed_bytes: rd_core::ByteCount,
    /// Everything not yet fetched, including entries that are paused, blocked or already
    /// downloaded and now being verified, repaired, unpacked or seeded.
    ///
    /// Deliberately wider than `transferring_remaining_bytes`: this is "how much is still
    /// outstanding", not "how much is on its way". The remaining time is built from the
    /// narrower figure, and the interface names the difference rather than blurring it.
    pub remaining_bytes: rd_core::ByteCount,
    /// Bytes still to fetch across the entries that are actually going to be fetched at the
    /// current rate — queued, waiting to retry, resolving or downloading.
    ///
    /// `None` while one of those entries has no known size, because the sum would then be a
    /// lower bound rather than the remainder.
    pub transferring_remaining_bytes: Option<rd_core::ByteCount>,
    /// Combined smoothed transfer rate of the whole queue, in bytes per second.
    pub bytes_per_second: u64,
    /// Seconds until the queue is through, at the current rate.
    ///
    /// `None` whenever a number would be invented rather than measured: nothing is moving, or
    /// one of the entries still to be fetched has no known size, which would make the figure a
    /// lower bound presented as an answer.
    pub eta_seconds: Option<u64>,
    /// The same queue by package, and only the bytes that are to be fetched: what the cards below
    /// the list show. The counts above are files.
    pub overview: super::QueueOverview,
    pub storage: Vec<StorageSpace>,
}

/// One entry's live rate and the remaining time it implies.
#[derive(Serialize, ToSchema)]
pub struct DownloadRateEntry {
    pub id: rd_core::DownloadId,
    pub bytes_per_second: u64,
    /// `None` when the size is unknown or the entry is not moving.
    pub eta_seconds: Option<u64>,
    /// NNTP connections working for this Usenet file right now (RD-1270-21). Files share the
    /// servers' connections, and one shared by two files counts half for each, so the files
    /// never add up to more than `usenet_servers` has busy. `None` for every other transport
    /// and for a file waiting for a free connection.
    pub connections: Option<u32>,
    /// Why the transfer is slow, only where it is measured (RD-1710-02).
    pub slow_reason: Option<SlowTransferReason>,
}

/// What slows a running transfer down, judged by the speed it held itself. A line that was slow
/// from the start, a speed limit and a line shared by many files are none of these.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SlowTransferReason {
    /// The hoster sends far less than it did for this file before.
    Hoster,
    /// The drive writes slower than the bytes arrive.
    Drive,
}

impl From<rd_scheduler::SlowReason> for SlowTransferReason {
    fn from(reason: rd_scheduler::SlowReason) -> Self {
        match reason {
            rd_scheduler::SlowReason::Hoster => Self::Hoster,
            rd_scheduler::SlowReason::Drive => Self::Drive,
        }
    }
}

/// How far one entry is that a runner works on right now (RD-1480-18).
#[derive(Serialize, ToSchema)]
pub struct DownloadProgressEntry {
    pub id: rd_core::DownloadId,
    pub state: rd_core::DownloadState,
    pub committed_bytes: rd_core::ByteCount,
    /// `None` while the size is not known.
    pub total_bytes: Option<rd_core::ByteCount>,
}

/// Live transfer rates: the queue as a whole, every entry that is moving, how far every entry
/// at work is, and every queued entry that waits for a connection to its host.
///
/// Entries at rest are left out — their rate is zero and their remaining time is nothing, and
/// saying so for every finished download in a long list is pure payload.
#[derive(Serialize, ToSchema)]
pub struct DownloadRatesResponse {
    pub bytes_per_second: u64,
    /// The limit on all downloads together in force right now: the stricter of the hand-set one
    /// and the active bandwidth profile's; `None` without one. Limits of a host, an account, a
    /// category, a protocol or a package are not in it.
    pub limit_bytes_per_second: Option<u64>,
    /// Bytes still to fetch across queued, retrying, resolving and downloading entries;
    /// `None` while one of them has no known size.
    pub transferring_remaining_bytes: Option<rd_core::ByteCount>,
    /// Seconds until the queue is through, or `None` when no honest figure exists.
    pub eta_seconds: Option<u64>,
    /// What the summary's `overview` says, kept current between two of its readings.
    pub overview: super::QueueOverview,
    pub downloads: Vec<DownloadRateEntry>,
    /// Every entry a runner works on - resolving, downloading, verifying, repairing or
    /// extracting - with its bytes, so a client that holds the list follows a transfer without
    /// reading the list again. An entry missing here is no longer at work, and one whose `state`
    /// differs from the client's copy changed state: both mean the list has to be read.
    pub progress: Vec<DownloadProgressEntry>,
    /// Queued entries held back because their host has no free connection (RD-1130-02).
    /// They take no place among the files running at once meanwhile.
    pub waiting_for_host: Vec<DownloadHostWait>,
    /// Queued entries held back because every account that covers their hoster is at its
    /// limit for it (RD-1540-01).
    pub waiting_for_accounts: Vec<DownloadAccountWait>,
    /// Paused entries a running reconnect holds and queues again when it is over (RD-1640-08).
    /// Pausing the queue means them too; there is nothing to resume about them.
    pub paused_for_reconnect: Vec<rd_core::DownloadId>,
    /// The Usenet servers of the connection pool in force, in the order they are asked, with
    /// their busy connections (RD-1270-21). Empty until the first Usenet file has run.
    pub usenet_servers: Vec<UsenetServerConnections>,
}

/// One Usenet server's connections right now.
#[derive(Serialize, ToSchema)]
pub struct UsenetServerConnections {
    pub id: rd_core::UsenetServerId,
    /// Connections carrying an article request at this moment.
    pub busy: u32,
    /// The most the pool opens to this server: its own limit, lowered by
    /// `nntp_connections_per_file` when that is smaller. All running files share them.
    pub limit: u32,
}

/// A queued entry waiting for a connection to its host.
#[derive(Serialize, ToSchema)]
pub struct DownloadHostWait {
    pub id: rd_core::DownloadId,
    /// The host as the per-host connection limit counts it: lower case, no `www.`, no port.
    pub host: String,
}

/// A queued entry waiting for an account of its hoster (RD-1540-01).
#[derive(Serialize, ToSchema)]
pub struct DownloadAccountWait {
    /// The waiting download.
    pub id: rd_core::DownloadId,
    /// The hoster: lower case, no `www.`, an alias under the name its provider lists.
    pub host: String,
    /// When the first account that covers the hoster may serve it again.
    pub until: rd_core::Timestamp,
}

/// Figures only, for the desktop tray.
///
/// Deliberately not `DownloadSummaryResponse`: that one carries storage entries with their
/// paths, and this is served to the capture agent, whose token is scoped for handing links in.
/// The event stream is filtered to intake for the same reason — the full bus would carry
/// download paths and account names. Counts and byte totals say enough for an icon and a
/// tooltip and say nothing about what is being downloaded.
#[derive(Serialize, ToSchema)]
pub struct CaptureSummaryResponse {
    pub active: u32,
    pub queued: u32,
    pub failed: u32,
    /// Bytes committed across everything not finished, and the total where it is known.
    pub committed_bytes: rd_core::ByteCount,
    pub total_bytes: rd_core::ByteCount,
    /// The queue's smoothed transfer rate, in bytes per second.
    ///
    /// Served here so the tray shows the same figure as the web interface. The agent used to
    /// derive its own from two consecutive reads, unsmoothed, which meant two different
    /// answers to the same question; the service keeps the rate now (RD-104-02).
    pub bytes_per_second: u64,
    /// Seconds until the queue is through at that rate, or `null` when no honest figure
    /// exists: an entry still to be fetched whose size is unknown, a rate of zero, a paused
    /// transfer. The same rule the web interface follows, because it is the same number.
    ///
    /// Taken from the very `queue_rate()` value the rate above comes from (RD-108-01). The
    /// estimate was already being computed there and then dropped, so the tray had the rate
    /// but not the time it implies; a second formula here would have been a second answer to
    /// one question, which is the mistake RD-104-02 exists to have ended.
    pub eta_seconds: Option<u64>,
    /// Files paused, by a person or by a pause of the whole queue: what the tray's "resume all"
    /// would queue again (RD-1100-06). What a running reconnect has paused counts as queued: it
    /// goes on by itself (RD-1640-08).
    pub paused: u32,
    /// When the timed pause of the whole queue ends, while one holds (RD-190-20); the tray says
    /// "paused until" with it.
    pub paused_until: Option<rd_core::Timestamp>,
    /// Whether the token asking may control the queue (`capture:queue`, chosen when the agent was
    /// paired). The tray offers its queue and LinkGrabber entries only when it may (RD-1100-06,
    /// RD-1240-07).
    pub queue_control: bool,
    /// Accounts whose used-up traffic holds downloads back (RD-1190-14): their own files, or
    /// the whole queue, as the setting says. A count, not names: this token sees no accounts.
    pub traffic_held_accounts: u32,
    /// The soonest of those accounts' next traffic checks; the tray says "next check" with it.
    pub traffic_next_check: Option<rd_core::Timestamp>,
    /// What the agent is set to (`GET /api/v1/capture/agent-settings` answers the same): the
    /// clipboard pause, the shortcuts and the game mode. Here so the agent's one poll every five
    /// seconds is this one, not this and a second for its settings (RD-1560-23).
    pub agent_settings: rd_core::CaptureAgentSettings,
}

/// New name for a package **and** for the folder its files live in (RD-106-13).
#[derive(Deserialize, ToSchema)]
pub struct PackageFolderRequest {
    /// New name (1–200 characters), sanitized into a folder name by the same rules a file
    /// rename uses. A folder of that name that already exists is refused, not avoided.
    pub name: String,
}

/// Category and/or priority change for one package.
#[derive(Deserialize, ToSchema)]
pub struct PackageUpdateRequest {
    pub category_id: Option<rd_core::CategoryId>,
    /// Removes the category (default destination) when `true`.
    #[serde(default)]
    pub clear_category: bool,
    pub priority: Option<rd_core::DownloadPriority>,
    /// New display name (1–200 characters). A `{{password}}` marker in it is taken off and becomes
    /// the archive password unless `password` or `clear_password` is set too.
    pub name: Option<String>,
    /// Archive password used for extraction.
    ///
    /// Readable again on the package (RD-104-04); see `DownloadPackage::password`.
    pub password: Option<String>,
    /// Removes the stored archive password when `true`.
    #[serde(default)]
    pub clear_password: bool,
    /// Explicit post-processing level; see `clear_postprocess_level` to inherit again.
    pub postprocess_level: Option<rd_core::PostprocessLevel>,
    #[serde(default)]
    pub clear_postprocess_level: bool,
    /// Post-processing script file name inside the scripts directory.
    pub script: Option<String>,
    #[serde(default)]
    pub clear_script: bool,
}

/// Packages to extract manually.
#[derive(Deserialize, ToSchema)]
pub struct PackageExtractRequest {
    pub ids: Vec<rd_core::PackageId>,
}

/// Packages to remove from the download list.
///
/// `force` is the difference between tidying up and throwing work away: without it a package
/// whose files are still running, waiting or seeding is refused, because removing it cancels
/// those files and deletes what they had already written.
#[derive(Deserialize, ToSchema)]
pub struct PackageDeleteRequest {
    pub ids: Vec<rd_core::PackageId>,
    /// Cancels running files and removes the package anyway.
    #[serde(default)]
    pub force: bool,
    /// Deletes every file of the packages from disk as well, finished and seeding ones
    /// included; without it finished files stay in the destination folder. Extracted contents
    /// stay either way.
    #[serde(default)]
    pub delete_files: bool,
}

/// Which finished packages the "clear the list" action should remove.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PackageClearScope {
    /// Packages in which every file succeeded.
    Completed,
    /// Packages that hold a failed or blocked file, or whose post-processing failed, and have
    /// nothing left to do — removed with their files (see `delete_partial`).
    Failed,
    /// Every package that is not working any more, whatever the outcome.
    All,
    /// Every package, running ones included: what still runs or waits is cancelled and seeding
    /// is stopped before the packages go. Only a package being post-processed is left alone.
    /// Requires `confirmed`.
    Everything,
}

/// Bulk removal of packages from the download list.
#[derive(Deserialize, ToSchema)]
pub struct PackageClearRequest {
    pub scope: PackageClearScope,
    /// Also deletes what the unfinished files of the removed packages had written outside
    /// staging: tool fragments beside the target and an unfinished torrent's data. Incomplete
    /// staging files go with every removal; finished files stay. `failed` ignores it: that
    /// scope deletes every file of its packages, the finished ones too, while the setting
    /// `clear_failed_delete_files` is on (the default), and the unfinished ones otherwise.
    #[serde(default)]
    pub delete_partial: bool,
    /// The confirmation `everything` must carry; the server refuses that scope without it.
    #[serde(default)]
    pub confirmed: bool,
}

/// A package the clear pass deliberately left alone, and the stable code saying why.
#[derive(Serialize, ToSchema)]
pub struct PackageClearSkip {
    pub package_id: rd_core::PackageId,
    /// The package name, so the reader can find it without looking up the id.
    pub name: String,
    /// `package.members_active`, `package.members_seeding`, `package.postprocess_running`,
    /// `package.members_unfinished`, `package.postprocess_failed` or `package.not_unpacked`.
    pub code: String,
}

/// What a clear pass did: whole packages removed, and the ones it refused to touch.
#[derive(Serialize, ToSchema)]
pub struct PackageClearResponse {
    pub removed: usize,
    pub skipped: Vec<PackageClearSkip>,
}

/// New file name for a queued, paused or failed download.
#[derive(Deserialize, ToSchema)]
pub struct DownloadRenameRequest {
    pub file_name: String,
}

/// Category and/or priority change for several packages.
#[derive(Deserialize, ToSchema)]
pub struct PackageBulkRequest {
    pub ids: Vec<rd_core::PackageId>,
    pub category_id: Option<rd_core::CategoryId>,
    #[serde(default)]
    pub clear_category: bool,
    pub priority: Option<rd_core::DownloadPriority>,
    pub postprocess_level: Option<rd_core::PostprocessLevel>,
    #[serde(default)]
    pub clear_postprocess_level: bool,
    pub script: Option<String>,
    #[serde(default)]
    pub clear_script: bool,
}

/// Complete queue order; packages are positioned in the given sequence.
#[derive(Deserialize, ToSchema)]
pub struct PackageReorderRequest {
    pub ids: Vec<rd_core::PackageId>,
}

/// Complete file order of one package; the ids have to be exactly its files, each once.
#[derive(Deserialize, ToSchema)]
pub struct DownloadReorderRequest {
    pub package_id: rd_core::PackageId,
    pub ids: Vec<rd_core::DownloadId>,
}

/// Bulk action applied to individual files.
#[derive(Clone, Copy, Debug, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DownloadBulkAction {
    Pause,
    Resume,
    Cancel,
    Remove,
    /// Discards partial data and checkpoints and queues the file again from zero; a finished
    /// payload is left on disk, so the fresh attempt lands beside it under a free name.
    Reset,
    /// Like `Reset`, and deletes the finished payload as well.
    ResetDeleteFiles,
}

#[derive(Deserialize, ToSchema)]
pub struct DownloadBulkRequest {
    /// The files to act on, 1-500. Empty when `filter` names them instead; one of the two.
    #[serde(default)]
    pub ids: Vec<rd_core::DownloadId>,
    pub action: DownloadBulkAction,
    /// The files to act on by what they are rather than by id (RD-1190-15): every file in one
    /// of `states`, of one package when `package_id` is set. Not bounded by the 500 ids.
    #[serde(default)]
    pub filter: Option<DownloadBulkFilter>,
}

/// Which files a filtered bulk action takes; read when the action starts.
#[derive(Deserialize, ToSchema)]
pub struct DownloadBulkFilter {
    /// At least one state; a file in any of them is taken.
    pub states: Vec<rd_core::DownloadState>,
    /// Only the files of this package.
    #[serde(default)]
    pub package_id: Option<rd_core::PackageId>,
}

#[derive(Serialize, ToSchema)]
pub struct DownloadBulkResponse {
    pub affected: u32,
    pub errors: Vec<String>,
    /// The same refusals as `errors`, coded and in the same order, for the interface to
    /// translate; `errors` stays for the clients that read the English text.
    pub refusals: Vec<MessageResponse>,
}

/// Options for resetting a single file.
#[derive(Deserialize, ToSchema)]
pub struct DownloadResetRequest {
    /// Delete a finished payload as well. Off by default: a reset that keeps the file lets the
    /// fresh attempt land beside it instead of destroying the only copy.
    #[serde(default)]
    pub delete_completed_files: bool,
}

/// Files whose packages should be extracted.
#[derive(Deserialize, ToSchema)]
pub struct DownloadExtractRequest {
    pub ids: Vec<rd_core::DownloadId>,
}
