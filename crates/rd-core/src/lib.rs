//! Shared domain contracts for rDownloader.

#![warn(unreachable_pub)]

mod account_traffic;
mod address;
mod address_name;
mod audit;
mod audit_channel;
mod auth_flow;
mod auth_profile;
mod backup;
mod bandwidth;
mod capture;
mod capture_agent;
mod capture_game_mode;
mod collector;
mod cookie_file;
mod dedupe;
mod diagnostics;
mod download;
mod download_window;
mod event;
pub mod failpoint;
mod gallery;
mod git_release;
mod history;
mod hotfolder;
mod ids;
mod indexer;
mod log_filter;
mod media;
mod mfa;
mod multihoster;
mod network;
mod object_storage;
mod package_names;
mod postprocess;
mod postprocess_ready;
mod recording;
mod redact;
mod redact_marker;
mod redact_remote;
mod refusal;
mod remote;
mod remote_job;
mod request_template;
mod retired_hosts;
mod session;
mod settings;
mod short_address;
mod sorting;
mod source_identity;
mod source_set;
mod storage;
mod stream;
mod stream_schedule;
mod subscription;
pub mod text;
mod time;
mod timing;
mod toolpath;
mod torrent;
mod trace;
mod transform;
mod usenet;

pub use account_traffic::{
    AccountTrafficAction, TRAFFIC_EXHAUSTED_SUFFIX, is_account_traffic_exhausted,
};
pub use address::{AddressScope, address_scope, literal_address};
pub use address_name::AddressNames;
pub use multihoster::{
    DEFAULT_HOST_HOLD_SECONDS, HOST_HOLD_SUFFIXES, HOST_UNSUPPORTED_SUFFIX, canonical_host,
    canonical_host_with, host_hold_seconds, hoster_slug, is_host_hold, is_host_unsupported,
    is_login_throttled, multihoster_slug,
};
pub use refusal::{is_unanswered, refused_by_hoster};
pub use retired_hosts::support_ended;
// The plugin contract's vocabulary lives in `rd-plugin-types` since RD-1190-08 (CORE-06), so a
// change to the service's own types here rebuilds no plugin; re-exported so every service path
// keeps naming it `rd_core::…`.
pub use rd_plugin_types::{
    AccountId, ByteCount, ChecksumAlgorithm, Failure, FailureKind, LinkStatus, MAX_PERSISTED_BYTES,
    MAX_RETRY_AFTER_SECONDS, MessageParams, PluginId, PluginLinkCheck, ProxyProfileId,
};
// The host allowlist matcher lives in the registry, which `rd-core` depends on; re-exported so
// the crates above find it beside `address_scope` (RD-191-06, PLUG-17).
pub use audit::{
    AUDIT_RETENTION_DAYS_RANGE, AUDIT_RETENTION_RECORDS_RANGE, AUDIT_TOKEN_USE_INTERVAL_SECONDS,
    AuditAction, AuditActorKind, AuditOutcome, AuditRetentionSettings,
    DEFAULT_AUDIT_RETENTION_DAYS, DEFAULT_AUDIT_RETENTION_RECORDS,
};
pub use audit_channel::AuditChannel;
pub use auth_flow::{AuthFlow, AuthFlowState};
pub use auth_profile::{
    AuthMethod, AuthOrigin, AuthProfile, AuthProfileSelection, AuthScope, MAX_AUTH_CERTIFICATE,
    MAX_AUTH_COOKIES, MAX_AUTH_SECRET, ScopeError,
};
pub use backup::{BackupOrigin, BackupRunState, BackupVerifyState};
pub use bandwidth::{BandwidthSettings, DEFAULT_BANDWIDTH_TIMEZONE};
pub use capture::{
    API_ADMIN_SCOPE, API_CONFIG_SCOPE, API_INTAKE_SCOPE, API_METRICS_SCOPE, API_QUEUE_SCOPE,
    API_READ_SCOPE, API_SCOPE, API_SECRETS_SCOPE, CAPTURE_AGENT_PRODUCT, CAPTURE_CONTRACT_VERSION,
    CAPTURE_QUEUE_SCOPE, CAPTURE_SCOPE, CAPTURE_SERVER_UPDATE_SCOPE, CAPTURED_HEADER_ALLOWLIST,
    CaptureToken, CapturedHeader, CapturedRequest, MAX_CAPTURE_LINKS, MAX_CAPTURED_HEADER_NAME,
    MAX_CAPTURED_HEADERS, MAX_CAPTURED_VALUE, Scope, granted_scopes, is_allowed_captured_header,
    is_credential_header, scope_satisfies, scopes_grant, scopes_satisfy,
};
pub use capture_agent::{
    CaptureAgentSettings, CaptureCommand, CapturePlatform, CaptureShortcutReport, CaptureShortcuts,
    Family as ShortcutFamily, Pressed as ShortcutKeys, Shortcut, ShortcutProblem, ShortcutRefusal,
    ShortcutsUnavailable,
};
pub use capture_game_mode::{
    CaptureGameMode, GameModeAction, GameModeProblem, HOLD_MINUTES as GAME_MODE_HOLD_MINUTES,
    InForce as GameModeInForce, MAX_GAME_MODE_PROCESSES,
    RENEW_BEFORE_MINUTES as GAME_MODE_RENEW_BEFORE_MINUTES, process_key as game_mode_process_key,
};
pub use collector::{
    CODE_CHECK_NO_RESOLVER, CODE_CHECK_NO_SOURCE, CODE_CHECK_PLUGIN_DISABLED, LinkFilterAction,
    LinkFilterNameSyntax, LinkFilterRule, LinkFilterRuleId,
};
pub use collector::{
    CandidateMessage, CandidateMirror, Category, CategoryRule, CategoryRuleNameTarget,
    CollectorBatch, CollectorPackage, EnrichmentField, GrabberEntryKind, GrabberEntryRef,
    HotFolderConfig, HotFolderExecutor, ImportMode, IngressSource, LinkCandidate,
    LinkCandidateState, LinkCheckResult, MirrorFacet, MirrorHint, MirrorPreference, MirrorSource,
    StorageRootConfig, candidate_url, split_candidate_url,
};
pub use cookie_file::{
    CookieFileError, CookieRow, MAX_COOKIE_FILE, earliest_expiry as cookie_earliest_expiry,
    parse as parse_cookie_file, to_netscape_file,
};
pub use dedupe::{
    CODE_COLLISION_SKIPPED, CollisionDecision, CollisionPhase, CollisionPolicy,
    CollisionPolicySource, EffectiveCollisionPolicy, ReuseCapability, StorageOperationKind,
    StorageOperationState, effective_collision_policy,
};
pub use diagnostics::{
    DEFAULT_LOG_RETENTION_DAYS, DEFAULT_LOG_RETENTION_RECORDS, LOG_RETENTION_DAYS_RANGE,
    LOG_RETENTION_RECORDS_RANGE, LogLevel, LogRetentionSettings,
};
pub use download::{
    DownloadFigures, DownloadFile, DownloadKind, DownloadPackage, DownloadPriority, DownloadState,
    ExpectedChecksum, is_recovery_volume,
};
pub use download_window::{DownloadWindow, MAX_DOWNLOAD_WINDOW_SPANS, WeeklyWindow};
pub use event::{EventEnvelope, EventKind};
pub use gallery::{GALLERY_PROVIDER, GallerySettings};
pub use git_release::{
    GitArchitecture, GitForge, GitPlatform, GitReleaseOptions, MAX_ASSET_PATTERN_CHARS,
    MAX_ASSET_PATTERNS,
};
pub use history::{
    DEFAULT_HISTORY_RETENTION_DAYS, DEFAULT_HISTORY_RETENTION_ENTRIES, HISTORY_MAX_SOURCES,
    HISTORY_RETENTION_DAYS_RANGE, HISTORY_RETENTION_ENTRIES_RANGE, HistoryEntry, HistoryOutcome,
    HistoryRetentionSettings, history_source,
};
pub use hotfolder::{
    DEFAULT_HOTFOLDER_POLL_SECONDS, HOTFOLDER_POLL_SECONDS_RANGE, HotFolderSettings,
};
pub use ids::{
    AuthProfileId, AutomationId, AutomationRunId, AutomationVersionId, BandwidthProfileId,
    BandwidthWindowId, BatchId, CandidateId, CaptchaId, CaptureAgentId, CaptureTokenId, CategoryId,
    CategoryRuleId, ChunkId, CollectorPackageId, DownloadId, EventId, HotFolderId, IndexerId,
    MfaCredentialId, NotificationDeliveryId, NotificationRuleId, NotificationTargetId, NzbFileId,
    NzbImportId, NzbSegmentId, ObjectStorageProfileId, PackageId, RemoteCredentialId, RemoteJobId,
    SessionId, StorageRootId, StreamChannelId, StreamScheduleId, StreamScheduledRunId,
    SubscriptionId, SubscriptionItemId, SubscriptionRunId, UsenetServerId,
};
pub use indexer::{
    Indexer, IndexerListStyle, IndexerSearch, MAX_INDEXER_AGE_DAYS, MAX_INDEXER_PRETIME,
    MAX_INDEXER_QUERY_CHARS, MIN_INDEXER_QUERY_CHARS,
};
pub use log_filter::{
    LOG_DEBUG_MINUTES, LOG_DEBUG_SETTING_KEY, LogDebugArea, LogDebugWindow, LogLevelSettings,
    PLUGIN_LOG_SPAN, ServiceLogLevel, is_directive_safe_plugin_id,
};
pub use media::{
    AudioCodecFamily, AudioTrack, AudioTrackPolicy, CONTAINERS, ContainerCapabilities,
    CriteriaError, CriterionKind, CriterionMatch, DynamicRange, EmbedWarning, LEGACY_PRESETS,
    MAX_CRITERIA_TOKEN, MAX_CRITERIA_VALUES, MAX_MEDIA_FORMATS, MAX_MEDIA_TRACKS,
    MAX_PAUSE_SECONDS, MAX_SECTION_SECONDS, MEDIA_CONTRACT_VERSION, MEDIA_PROVIDER, MediaCandidate,
    MediaCandidateState, MediaCompatibilityWarning, MediaEmbedPolicy, MediaFormat,
    MediaFormatCriteria, MediaFormatInventory, MediaFormatKind, MediaInfo, MediaKind, MediaOutput,
    MediaPauses, MediaResolution, MediaSection, MediaSelection, MediaSelectionError,
    MediaSelectionUpdate, MediaSettings, MediaStrictness, MediaTarget, MediaVariant,
    RELAXATION_ORDER, ResolvedFormatPlan, SponsorBlockPolicy, SponsorCategory, SponsorMode,
    SubtitleMode, SubtitlePolicy, SubtitleSource, SubtitleTrack, TrackSelection, TrackWarning,
    VideoCodecFamily, capabilities, effective_policy, embed_warnings, is_audio_only,
    is_criteria_token, supports_audio_codec, supports_chapters, supports_multiple_audio,
    supports_subtitles, supports_thumbnail, supports_video_codec, track_warnings,
};
pub use mfa::{MfaCredential, MfaKind, MfaStatus};
pub use network::{Account, ProxyKind, ProxyProfile, ResolverPin, ResolverRoute};
pub use object_storage::{
    MAX_OBJECT_ACCESS_KEY, MAX_OBJECT_ENDPOINT, MAX_OBJECT_KEY, MAX_OBJECT_SECRET,
    OBJECT_STORAGE_PROVIDER, ObjectAddress, ObjectAddressing, ObjectCredentialSource,
    ObjectStorageProfile, ObjectStorageProvider, ProfileChoiceError, is_valid_bucket_name,
    is_valid_container_name, is_valid_gcs_bucket_name, select_profile,
};
pub use package_names::{
    MAX_PACKAGE_NAME_REGEX_CHARS, MAX_PACKAGE_NAME_REGEX_RULES, PackageNameRegex, PackageNameRules,
    PackageNameRulesOverride, PackageNaming,
};
pub use postprocess::{
    ExtractionResult, NOT_UNPACKED_CODE, PackageState, PostprocessHold, PostprocessHoldGuard,
    PostprocessLevel, PostprocessStage, PostprocessStatus, is_par2_index, is_par2_volume,
    par2_volume_belongs_to, par2_volume_blocks,
};
pub use postprocess_ready::{parts_missing, ready_for_postprocess};
pub use rd_provider_registry::{WildcardApex, host_pattern_matches};
pub use recording::{
    MAX_RECONNECTS, MAX_SEGMENTS, MAX_SPLIT_MINUTES, MIN_SPLIT_MEGABYTES, MIN_SPLIT_MINUTES,
    RecordingPolicy, RecordingSegment, RecordingState, RemuxTarget, SegmentEnd, SidecarOutcome,
    SidecarPolicy, SidecarStatus, SplitPolicy, segment_name,
};
pub use redact::{
    REDACTION_PLACEHOLDER, Redacted, SIGNED_QUERY_MARKERS, SIGNED_QUERY_SECRETS, error_with_causes,
    is_secret_parameter, is_signed_url, redact_failure, redact_header_value, redact_params,
    redact_text, redact_url, signed_url_expiry,
};
pub use redact_marker::{mask_password_marker, may_hold_password_marker};
pub use redact_remote::{redact_remote, redact_remote_in, remote_place};
pub use remote::path as remote_path;
pub use remote::{
    FTP_PROVIDER, ListingLimit, MAX_REMOTE_DEPTH, MAX_REMOTE_ENTRIES, MAX_REMOTE_HOST,
    MAX_REMOTE_KEY, MAX_REMOTE_PATH, MAX_REMOTE_SECRET, REMOTE_CONTRACT_VERSION, RemoteAuthMode,
    RemoteCandidateState, RemoteCredential, RemoteEntry, RemoteFamily, RemoteListing,
    RemoteListingPlan, RemoteListingSummary, RemoteProtocol, RemoteSettings, RemoteTarget,
    ResolvedRemoteEntry, ResolvedRemoteListing, SFTP_PROVIDER, SshHostKey, WEBDAV_PROVIDER,
    is_safe_relative_path, resolve_listing,
};
pub use remote_job::{
    MAX_POLL_SECONDS, MAX_SUBMIT_ATTEMPTS, MIN_POLL_SECONDS, RemoteJob, RemoteJobFile,
    RemoteJobSourceKind, RemoteJobState, SubmitStep,
};
pub use request_template::{
    CapturedBody, CredentialCategory, MAX_APPROVED_ORIGINS, MAX_BODY_FIELD_NAMES,
    MAX_REPLAY_BODY_B64, MAX_REPLAY_BODY_BYTES, REQUEST_TEMPLATE_VERSION, ReplayBlockReason,
    ReplayBodyKind, ReplayConsent, ReplayMethod, ReplaySummary, RequestTemplate,
    credential_categories, derive_approved_origins, needs_consent, origin_of, stable_hash,
};
pub use session::{
    DEFAULT_SESSION_IDLE_HOURS, DEFAULT_SESSION_MAX_HOURS, MARK_ISSUE_LIMIT, MARK_ISSUE_PAUSE,
    MARK_RENEW_AFTER, MAX_USER_AGENT, MarkIssue, MarkState, SESSION_IDLE_HOURS_RANGE,
    SESSION_MAX_HOURS_RANGE, STAY_UNUSED, Session, SessionLimits, SessionMark, SignInMethod,
    truncate_user_agent,
};
pub use settings::{
    DEFAULT_CLAMD_ADDRESS, DEFAULT_MALWARE_SCAN_MAX_BYTES, DEFAULT_MALWARE_SCAN_TIMEOUT_SECONDS,
    PostprocessSettings, ServiceSwitches,
};
pub use short_address::{may_hold_address, shorten_address, shorten_addresses};
pub use sorting::{SortKind, SortTemplates};
pub use source_identity::{
    SourceIdentity, SourceIdentityKind, host_key, magnet_info_hash,
    normalized_url as normalized_source_url,
};
pub use source_set::{
    CODE_INTERNAL_ADDRESS, CODE_NO_USABLE_SOURCE, CODE_PIECE_MISMATCH, CODE_SOURCE_SIZE_MISMATCH,
    CandidateSource, DownloadSource, MAX_PIECE_LENGTH, MAX_PIECES, MAX_SOURCE_URL, MAX_SOURCES,
    MIN_PIECE_LENGTH, PieceHashes, SetSource, SourceOutcome, SourceProtocol, SourceSet,
    SourceState, StatedHash, metalink_algorithm, source_backoff,
};
pub use storage::{
    DEFAULT_MINIMUM_FREE_BYTES, DEFAULT_UNKNOWN_SIZE_HEADROOM, MAX_UNKNOWN_SIZE_HEADROOM,
    StorageSettings,
};
pub use stream::{RECORD_PROVIDER, StreamChannel, StreamSettings};
pub use stream_schedule::{
    MAX_ROLL_MINUTES, MAX_WINDOW_MINUTES, MINUTES_PER_DAY, PLANNING_HORIZON_DAYS, ScheduleError,
    ScheduleKind, ScheduledRunState, StreamSchedule, StreamScheduledRun,
};
pub use subscription::{
    BacklogPolicy, CategoryMapping, DEFAULT_POLL_INTERVAL_SECONDS, FilterReason,
    GIT_RELEASE_MIN_POLL_INTERVAL_SECONDS, MAX_CATEGORY_MAPPINGS, MAX_FILTER_PATTERNS,
    MAX_ITEM_KEY, MAX_ITEMS_PER_POLL, MAX_POLL_INTERVAL_SECONDS, MAX_SCRIPT_ARGUMENT_CHARS,
    MAX_SCRIPT_ARGUMENTS, MIN_POLL_INTERVAL_SECONDS, SCRIPT_URL_SCHEME,
    SITE_RULE_MIN_POLL_INTERVAL_SECONDS, Subscription, SubscriptionBulkStateResponse,
    SubscriptionCardRatio, SubscriptionFilters, SubscriptionHistoryClearResponse, SubscriptionItem,
    SubscriptionItemCounts, SubscriptionItemPage, SubscriptionItemState, SubscriptionKind,
    SubscriptionMode, SubscriptionReviewCount, SubscriptionReviewSummary, SubscriptionRun,
    SubscriptionSettings, SubscriptionView,
};
// The time types every crate stores and sends, byte-identical to chrono (RD-1440-05).
pub use time::{
    Date, IanaZone, SecondsFormat, SignedDuration, TimeParseError, Timestamp, UnknownZone,
};
pub use timing::{RETRY_JITTER_PERCENT, clamp_retry_after, exponential_backoff, jitter};
pub use toolpath::{
    ManagedTool, ManagedToolResolver, ManagedToolSettings, ResolvedTool, ToolLease, ToolSource,
    VENDOR_DIR_NAME, data_directory, executable_in, locate_tool, locate_tool_leased, managed_tool,
    on_search_path, set_data_directory, set_managed_tool_resolver, vendor_directories,
};
pub use torrent::{
    DEFAULT_PEER_PAGE, DEFAULT_TORRENT_ACTIVE_DOWNLOADS, EffectiveSeedingPolicy,
    MAX_EXCLUSION_PATTERN_LENGTH, MAX_EXCLUSION_PATTERNS, MAX_PEER_PAGE, MAX_SEED_RATIO,
    MAX_SEED_TIME_MINUTES, MAX_TORRENT_ACTIVE_DOWNLOADS, MAX_TORRENT_ACTIVE_SEEDS,
    MAX_TORRENT_TRACKERS, MAX_TRACKER_URL, MIN_SEED_RATIO, PIECE_BUCKETS, PolicySource,
    ResolvedTorrentPlan, SeedAccounting, SeedTimeLimit, SeedingPolicyOverride,
    TORRENT_CONTENT_TYPES, TORRENT_CONTRACT_VERSION, TORRENT_PROVIDER,
    TRACKER_REDACTION_PLACEHOLDER, TorrentAggregateStats, TorrentCandidateState,
    TorrentCandidateSummary, TorrentEngineCapabilities, TorrentFileDecision, TorrentFileEntry,
    TorrentFilePlan, TorrentFilePriority, TorrentJobState, TorrentListenMode, TorrentMetadataInfo,
    TorrentMetadataState, TorrentPeerEntry, TorrentPeerPage, TorrentPieceAvailability,
    TorrentRecheck, TorrentRelocation, TorrentSequentialMode, TorrentSettings, TorrentTracker,
    TrackerBlock, TrackerOrigin, TrackerScrape, glob_match, mask_peer_address, redact_tracker_url,
    resolve_plan, resolve_seeding_policy, tracker_id,
};
pub use trace::{
    DEFAULT_OTLP_TIMEOUT_SECONDS, OTLP_TIMEOUT_SECONDS_RANGE, OtelSettings, TRACE_FIELD,
    TraceContext, is_valid_otlp_endpoint,
};
pub use transform::{
    BLOCK_BYTES, CIPHER_AES_128_CTR, CODE_CHECKPOINT_MISMATCH, CODE_CIPHER_UNKNOWN,
    CODE_INTEGRITY_MISMATCH, CODE_INTEGRITY_UNKNOWN, CODE_KEY_MISSING, CODE_PARAMETERS_INVALID,
    CipherSpec, ContentTransform, INTEGRITY_CBC_MAC_CHAIN, IntegritySpec, MAX_BOUNDARIES,
    TransformKey,
};
pub use usenet::{
    NZB_CONTENT_TYPES, NZB_PROVIDER, NzbFileStatus, NzbHandOver, NzbImport, NzbImportState,
    NzbSegmentState, NzbSegmentStatus, PostprocessKind, PostprocessState, PostprocessStep,
    UsenetQuota, UsenetQuotaAction, UsenetServer, provider_for_media_type,
};

/// Serde default for a flag whose absence means "yes".
///
/// Used where a field was added to a type that is already persisted: a stored value written
/// before the field existed has to read back as the behaviour that was in force then.
pub(crate) const fn default_true() -> bool {
    true
}

/// The `User-Agent` the service's own requests send: `rDownloader/<version>`.
///
/// A macro rather than a constant because the version has to be the application's: `rd-core`
/// carries a version of its own, so `CARGO_PKG_VERSION` is read in the crate that sends the
/// request.
#[macro_export]
macro_rules! user_agent {
    () => {
        concat!("rDownloader/", env!("CARGO_PKG_VERSION"))
    };
}
