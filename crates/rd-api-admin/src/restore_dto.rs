//! What the restore routes take and answer (RD-160-03).
//!
//! The passphrase travels in a request body only, `write_only` in the contract, and is never
//! part of an answer, a log line or an audit record.

use rd_core::Timestamp;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

/// Which archive to open: exactly one of the three.
#[derive(Clone, Debug, Default, Deserialize, ToSchema)]
pub struct RestoreSourceRequest {
    /// An archive uploaded through `/api/v1/backups/restore/uploads`.
    #[serde(default)]
    pub upload_id: Option<String>,
    /// An absolute path to an archive on this machine (a mounted NAS included).
    #[serde(default)]
    pub path: Option<String>,
    /// A successful run of the history, read from its local folder.
    #[serde(default)]
    pub run_id: Option<String>,
}

/// A storage root of the backup, moved to a folder on this machine.
#[derive(Clone, Debug, Deserialize, ToSchema)]
pub struct RestoreMappingRequest {
    pub storage_root_id: String,
    /// Absolute on this machine.
    pub path: String,
}

/// A preview: the archive and the passphrase, nothing else.
#[derive(Deserialize, ToSchema)]
pub struct RestorePreviewRequest {
    pub source: RestoreSourceRequest,
    #[schema(write_only)]
    pub passphrase: String,
}

/// A test restore or a restore: the archive, the passphrase and the storage roots to move.
#[derive(Deserialize, ToSchema)]
pub struct RestoreRequest {
    pub source: RestoreSourceRequest,
    #[schema(write_only)]
    pub passphrase: String,
    #[serde(default)]
    pub mappings: Vec<RestoreMappingRequest>,
    /// The administrator password, typed again: the restore itself asks for it from a signed-in
    /// session (RD-1190-19); the test restore does not read it.
    #[serde(default)]
    #[schema(write_only)]
    pub password: Option<String>,
}

/// An upload in progress.
#[derive(Serialize, ToSchema)]
pub struct RestoreUploadResponse {
    pub id: String,
    /// Bytes received so far; the next chunk starts here.
    pub size: u64,
    /// The largest chunk one request may carry.
    pub chunk_limit: u64,
}

/// Where the next chunk of an upload starts.
#[derive(Deserialize, IntoParams)]
pub struct RestoreUploadChunkQuery {
    pub offset: u64,
}

/// One kind of member of the archive.
#[derive(Serialize, ToSchema)]
pub struct RestorePartGroupResponse {
    /// `settings`, `database`, `plugin_trust`, `partial_transfers`, `torrent_session`,
    /// `torrent_file`, `script` (one of the user's own scripts), `password_list` (the archive
    /// password list), `plugin` (one file of an installed plugin) or `credentials` (the sealed
    /// credentials beside those of the settings).
    pub kind: String,
    pub count: usize,
    pub size: u64,
}

/// A storage root the backup names.
#[derive(Serialize, ToSchema)]
pub struct RestoreRootResponse {
    pub id: String,
    pub name: String,
    pub path: String,
    /// Whether the path is an absolute path on this machine; a path from another system
    /// wants a mapping.
    pub native: bool,
    /// Whether the folder is there.
    pub exists_here: bool,
    /// It lies on another computer and was not looked at, because nobody has signed in yet.
    pub not_checked: bool,
}

/// Another stored path the backup refers to.
#[derive(Serialize, ToSchema)]
pub struct RestorePathResponse {
    /// `hotfolder` or `partial_transfer`.
    pub kind: String,
    pub path: String,
    pub native: bool,
}

/// Something the backup could not hold when it was made.
#[derive(Serialize, ToSchema)]
pub struct RestoreLeftOutResponse {
    /// A stable code, translated like an error code.
    pub code: String,
    pub count: u64,
}

/// What a preview found, from the manifest and the small parts only.
#[derive(Serialize, ToSchema)]
pub struct RestorePreviewResponse {
    pub archive_name: String,
    pub archive_size: u64,
    pub format_version: u32,
    /// The version of rDownloader that wrote the backup.
    pub app_version: String,
    /// The version running here.
    pub current_version: String,
    /// Whether a newer version wrote the backup; its database may not open here.
    pub from_newer_version: bool,
    pub created_at: Timestamp,
    pub parts: Vec<RestorePartGroupResponse>,
    pub storage_roots: Vec<RestoreRootResponse>,
    /// Hot folders and unfinished transfers' folders, the first fifty.
    pub paths: Vec<RestorePathResponse>,
    pub categories: usize,
    pub accounts: usize,
    pub proxy_profiles: usize,
    pub usenet_servers: usize,
    pub subscriptions: usize,
    pub hotfolders: usize,
    /// Whether the settings carry their credentials, sealed.
    pub credentials_included: bool,
    pub plugin_trust_rows: usize,
    /// The plugin authors' keys the old installation had confirmed; the restored one trusts them.
    pub trusted_keys: Vec<RestoreTrustedKeyResponse>,
    pub partial_transfers: usize,
    /// Whether the backup knows which plugins were installed. A restore then replaces the ones
    /// here; without it, from a version before 1.72, the ones here stay.
    pub plugins_included: bool,
    /// The installed plugins, by name.
    pub plugins: Vec<RestorePluginResponse>,
    /// The accesses beside accounts, proxies and Usenet servers. Names, never values.
    pub accesses: Vec<RestoreAccessResponse>,
    /// Whether signing in asked for a second factor. No backup carries one: it has to be set up
    /// again after a restore on another machine.
    pub second_factor: bool,
    /// What the backup had to leave out: scripts, the password list, plugins, credentials.
    pub left_out: Vec<RestoreLeftOutResponse>,
}

/// An installed plugin the backup brings.
#[derive(Serialize, ToSchema)]
pub struct RestorePluginResponse {
    /// The plugin's id from its manifest.
    pub id: String,
    /// The plugin's name from its manifest.
    pub name: String,
    /// The version in the backup; a newer bundled one is used instead.
    pub version: String,
    /// Whether the plugin was switched on.
    pub enabled: bool,
}

/// A plugin author's signing key the backup brings.
#[derive(Serialize, ToSchema)]
pub struct RestoreTrustedKeyResponse {
    /// The id a package names its key by.
    pub id: String,
    /// The fingerprint of the public key, as it was confirmed on the old installation.
    pub fingerprint: String,
}

/// The accesses of one kind the backup brings.
#[derive(Serialize, ToSchema)]
pub struct RestoreAccessResponse {
    /// `notification_target`, `remote_credential`, `object_storage` or `sign_in`.
    pub kind: String,
    /// What each one is called in the backup; never its value.
    pub names: Vec<String>,
}

/// A finding of a test restore or a restore.
#[derive(Clone, Serialize, ToSchema)]
pub struct RestoreProblemResponse {
    /// `error` refuses the restore; `warning` is something to do after it.
    pub severity: String,
    /// A stable code, translated like an error code.
    pub code: String,
    pub count: usize,
    /// The first few paths or rows it concerns.
    pub examples: Vec<String>,
}

/// Which migrations wrote the database copy.
#[derive(Serialize, ToSchema)]
pub struct RestoreSchemaResponse {
    pub applied: Option<i64>,
    pub known: i64,
    /// Migrations the test restore applied to the copy.
    pub migrated: usize,
}

/// How much the backup brings: the database copy's rows, and the files beside it.
#[derive(Serialize, ToSchema)]
pub struct RestoreCountsResponse {
    pub packages: u64,
    pub downloads: u64,
    pub unfinished: u64,
    pub torrents: u64,
    pub storage_roots: u64,
    pub categories: u64,
    pub accounts: u64,
    pub hotfolders: u64,
    /// The user's own scripts: programs this installation runs after the restore.
    pub scripts: usize,
    /// The plugin packages that passed the check of an install, each version one.
    pub plugins: usize,
    /// Whether the archive password list comes back.
    pub password_list: bool,
}

/// A storage root and where the restore puts it.
#[derive(Serialize, ToSchema)]
pub struct RestoreRootPlanResponse {
    pub id: String,
    pub path: String,
    pub native: bool,
    pub mapped_to: Option<String>,
    /// Whether the folder the root ends up on exists here now.
    pub exists_here: bool,
    /// That folder lies on another computer and was not looked at, because nobody has signed in
    /// yet.
    pub not_checked: bool,
}

/// What a test restore found; the same report a restore answers with.
#[derive(Serialize, ToSchema)]
pub struct RestoreReportResponse {
    /// No finding of severity `error`.
    pub ok: bool,
    pub schema: RestoreSchemaResponse,
    pub counts: RestoreCountsResponse,
    pub roots: Vec<RestoreRootPlanResponse>,
    /// Stored paths moved with their root.
    pub moved_paths: usize,
    pub restored_credentials: usize,
    pub problems: Vec<RestoreProblemResponse>,
}

/// Where a restore stands.
#[derive(Serialize, ToSchema)]
pub struct RestoreStatusResponse {
    /// `none`, `staged` (the next start switches), `switching` (a start is switching now) or
    /// `failed` (the restored state did not start; the previous one runs).
    pub state: String,
    pub archive_name: Option<String>,
    pub staged_at: Option<Timestamp>,
    pub backup_created_at: Option<Timestamp>,
    pub app_version: Option<String>,
    pub failed_at: Option<Timestamp>,
    pub reason: Option<String>,
}

/// A staged restore, and the report of the checks it passed.
#[derive(Serialize, ToSchema)]
pub struct RestoreStagedResponse {
    pub status: RestoreStatusResponse,
    pub report: RestoreReportResponse,
}

/// Opens the restore of an installation nobody set up yet.
#[derive(Deserialize, ToSchema)]
pub struct SetupRestoreOpenRequest {
    /// How large the archive to upload is; without it the archive lies on this machine.
    #[serde(default)]
    pub upload_size: Option<u64>,
}

/// An opened restore of a new installation.
#[derive(Serialize, ToSchema)]
pub struct SetupRestoreResponse {
    /// Sent as the header `x-setup-restore` with every further step. Opening another restore
    /// ends this one.
    pub attempt: String,
    /// The largest chunk one upload request may carry.
    pub chunk_limit: u64,
}

/// What the archive of a new installation's restore holds.
#[derive(Serialize, ToSchema)]
pub struct SetupRestorePreviewResponse {
    /// What the backup holds.
    pub preview: RestorePreviewResponse,
    /// The service's own download folder, for storage locations whose path does not exist here.
    pub suggested_storage_path: String,
}

/// The size an upload has reached.
#[derive(Serialize, ToSchema)]
pub struct SetupRestoreUploadResponse {
    /// How many bytes of the archive have arrived.
    pub size: u64,
}

/// Reads the archive of a new installation's restore.
#[derive(Deserialize, ToSchema)]
pub struct SetupRestorePreviewRequest {
    /// An archive on the machine the service runs on; without it the uploaded one.
    #[serde(default)]
    pub path: Option<String>,
    /// The backup's passphrase.
    #[schema(write_only)]
    pub passphrase: String,
}

/// Restores the archive the preview read.
#[derive(Deserialize, ToSchema)]
pub struct SetupRestoreRequest {
    /// The backup's passphrase, asked for again.
    #[schema(write_only)]
    pub passphrase: String,
    /// A folder here for each storage location whose path does not exist.
    #[serde(default)]
    pub mappings: Vec<RestoreMappingRequest>,
    /// The administrator password for a backup that has none; ignored when it has one. The start
    /// answers `backup.setup_password_needed` when it is missing.
    #[serde(default)]
    #[schema(write_only)]
    pub new_password: Option<String>,
}

/// What became of the restore of a new installation.
#[derive(Serialize, ToSchema)]
pub struct SetupRestoreResultResponse {
    /// `refused` (the report says why; nothing changed), `restarting` or `restart_needed` (the
    /// service has to be started again by hand).
    pub state: String,
    /// How a restart goes: `self`, `supervisor` or `manual`.
    pub how: Option<String>,
    /// What the check found.
    pub report: RestoreReportResponse,
}
