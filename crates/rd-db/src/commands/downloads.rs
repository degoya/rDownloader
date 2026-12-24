//! The commands of `writer/downloads.rs`.

use rd_core::{ChunkId, DownloadFile, DownloadId, DownloadState, Timestamp};

use super::Reply;
use crate::models::{NewDownload, NewPackage, PersistedChunk};

/// An edit of one queue row's torrent state, applied inside the writer; `false` leaves the
/// stored state as it was.
///
/// Held behind a mutex only so the command stays `Sync` like every other one; the edit runs
/// exactly once and is never shared.
pub(crate) struct TorrentStateEdit(std::sync::Mutex<Option<EditFn>>);

type EditFn = Box<dyn FnOnce(&mut rd_core::TorrentJobState) -> bool + Send>;

impl TorrentStateEdit {
    pub(crate) fn new(
        edit: impl FnOnce(&mut rd_core::TorrentJobState) -> bool + Send + 'static,
    ) -> Self {
        Self(std::sync::Mutex::new(Some(Box::new(edit))))
    }

    /// Runs the edit; `false` when it declined.
    pub(crate) fn apply(self, state: &mut rd_core::TorrentJobState) -> bool {
        self.0
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some_and(|edit| edit(state))
    }
}

/// The commands `Writer::handle_downloads` applies.
// `CreateDownload` outweighs the rest of the area; every message is as large as the largest
// command, as it was with one flat enum.
#[expect(clippy::large_enum_variant)]
pub(crate) enum DownloadsCommand {
    CreatePackage {
        package: NewPackage,
        kind: rd_core::DownloadKind,
        reply: Reply<rd_core::DownloadPackage>,
    },
    CreateDownload {
        download: NewDownload,
        /// Every source of the file and its hashes (RD-150-03), written in the same
        /// transaction as the row.
        sources: Option<Box<rd_core::SourceSet>>,
        /// The request named the account by hand: the row keeps it at every start
        /// (RD-1540-01), written in the same transaction as the row.
        fixed_account: bool,
        reply: Reply<DownloadFile>,
    },
    /// One event for the rows one enqueue created (RD-1120-17).
    AnnounceCreated {
        package_id: rd_core::PackageId,
        ids: Vec<DownloadId>,
        reply: Reply<()>,
    },
    TransitionDownload {
        id: DownloadId,
        next: DownloadState,
        reply: Reply<DownloadFile>,
    },
    /// Queues a row its enqueue wrote paused, unless somebody touched it since `created_at`.
    JoinQueue {
        id: DownloadId,
        created_at: Timestamp,
        reply: Reply<DownloadFile>,
    },
    /// Blocks a download and records why, so a release path can tell the causes apart.
    BlockDownload {
        id: DownloadId,
        /// Stable identifier of the cause; the caller owns the vocabulary.
        reason: String,
        reply: Reply<DownloadFile>,
    },
    DeleteDownload {
        id: DownloadId,
        reply: Reply<()>,
    },
    /// Removes many inactive rows in one transaction (RD-1120-17); one answer per id, in order,
    /// and the mirrors that went with their finished row (RD-1650-11).
    DeleteDownloads {
        ids: Vec<DownloadId>,
        /// Finished row and the mirror that goes with it.
        mirrors: Vec<(DownloadId, DownloadId)>,
        reply: Reply<(Vec<anyhow::Result<()>>, Vec<DownloadId>)>,
    },
    /// Pauses many waiting rows in one transaction (RD-1250-08); one answer per id, in order,
    /// `true` for a row that moved.
    PauseDownloads {
        ids: Vec<DownloadId>,
        reply: Reply<Vec<anyhow::Result<bool>>>,
    },
    /// Queues many rows again in one transaction (RD-1250-08); one answer per id, in order,
    /// `false` for a waiting mirror the scheduler resumes on its own.
    ResumeDownloads {
        ids: Vec<DownloadId>,
        reply: Reply<Vec<anyhow::Result<bool>>>,
    },
    /// Removes a package that has no files, for a caller with no download id to offer.
    DeleteEmptyPackage {
        id: rd_core::PackageId,
        reply: Reply<bool>,
    },
    CheckpointChunk {
        chunk_id: ChunkId,
        committed_offset: u64,
        reply: Reply<()>,
    },
    /// Records one finished provider-chunk MAC of a transformed stream (RD-103-02).
    CheckpointChunkMac {
        download_id: DownloadId,
        /// `ContentTransform::fingerprint` of the description that produced it. A row
        /// written by any other description is dropped rather than mixed in.
        fingerprint: String,
        index: u64,
        mac: [u8; 16],
        reply: Reply<()>,
    },
    /// Progress of a runner-driven file (no chunk rows), e.g. media downloads.
    SetDownloadProgress {
        id: DownloadId,
        committed_bytes: u64,
        total_bytes: Option<u64>,
        reply: Reply<()>,
    },
    /// Replaces the torrent state blob of one link candidate.
    SetCandidateTorrentState {
        id: rd_core::CandidateId,
        /// Boxed: the file tree makes this by far the largest command variant.
        state: Box<rd_core::TorrentCandidateState>,
        reply: Reply<()>,
    },
    /// Replaces the torrent state blob of one queue row.
    SetDownloadTorrentState {
        id: DownloadId,
        state: Box<rd_core::TorrentJobState>,
        reply: Reply<()>,
    },
    /// Reads, edits and writes the torrent state blob of one queue row in one step, so no
    /// other write lands between the read and the write.
    UpdateDownloadTorrentState {
        id: DownloadId,
        edit: TorrentStateEdit,
        reply: Reply<rd_core::TorrentJobState>,
    },
    PrepareTransfer {
        id: DownloadId,
        total_bytes: Option<u64>,
        etag: Option<String>,
        last_modified: Option<String>,
        chunks: Vec<PersistedChunk>,
        reply: Reply<()>,
    },
    RecordFailure {
        id: DownloadId,
        failure: rd_core::Failure,
        retry_at: Option<Timestamp>,
        reply: Reply<DownloadFile>,
    },
    /// When the automatic retry takes a failed download up again (RD-191-12).
    ScheduleAutoRetry {
        id: DownloadId,
        at: Option<Timestamp>,
        reply: Reply<bool>,
    },
    /// A failed download back to `queued` with a fresh retry budget: a round of the automatic
    /// retry (counted) or a person's resume.
    RequeueFailed {
        id: DownloadId,
        auto_retry: bool,
        reply: Reply<Option<DownloadFile>>,
    },
    CompleteDownload {
        id: DownloadId,
        final_name: String,
        checksum: Option<rd_core::ExpectedChecksum>,
        reply: Reply<DownloadFile>,
    },
    SetFileName {
        id: DownloadId,
        file_name: String,
        reply: Reply<()>,
    },
    /// The name a media download writes to, its alone in the folder (RD-1620-12).
    ClaimMediaOutput {
        id: DownloadId,
        output: String,
        file_name: String,
        reply: Reply<bool>,
    },
    /// The vault reference of this download's transform key (RD-120-11).
    ///
    /// `None` clears it, which is what a download whose transform went away needs; the vault
    /// entry itself is removed by the caller, because the writer owns rows and not files.
    SetTransformKeyRef {
        id: DownloadId,
        reference: Option<String>,
        reply: Reply<()>,
    },
    RenameDownload {
        id: DownloadId,
        file_name: String,
        reply: Reply<DownloadFile>,
    },
    ClaimResolverRefresh {
        id: DownloadId,
        reply: Reply<bool>,
    },
    ClaimReplayRefresh {
        id: DownloadId,
        reply: Reply<bool>,
    },
    ResetDownload {
        id: DownloadId,
        reply: Reply<rd_core::DownloadFile>,
    },
    ResetTransfer {
        id: DownloadId,
        reply: Reply<()>,
    },
    SetCandidateReplayConsent {
        id: rd_core::CandidateId,
        consent: Box<Option<rd_core::ReplayConsent>>,
        reply: Reply<()>,
    },
    ClaimResolverPin {
        id: DownloadId,
        pin: rd_core::ResolverPin,
        reply: Reply<rd_core::ResolverPin>,
    },
    ClearUnsatisfiableResolverPins {
        /// `(plugin_id, version)` of every resolver this build can actually provide.
        available: Vec<(String, String)>,
        reply: Reply<u64>,
    },
    /// Points a download that is not running at one exact resolver version (RD-140-02).
    PinDownloadResolver {
        id: DownloadId,
        pin: rd_core::ResolverPin,
        reply: Reply<()>,
    },
    /// Drops the resolver pin of a download that is not running (RD-1210-01).
    ReleaseResolverPin {
        id: DownloadId,
        reply: Reply<Option<rd_core::ResolverPin>>,
    },
    /// Writes what an immediate re-resolve found on a download that is not running
    /// (RD-1250-05).
    RecordResolution {
        id: DownloadId,
        file_name: Option<String>,
        total_bytes: Option<u64>,
        failure: Option<rd_core::Failure>,
        reply: Reply<()>,
    },
    /// Moves a download to another account that covers its hoster (RD-1540-01): before a
    /// start, or after an attempt the account's limit for the hoster ended, then with the
    /// failure and the state the file waits in.
    SwitchAccount {
        id: DownloadId,
        account_id: rd_core::AccountId,
        after: Option<(rd_core::Failure, Option<Timestamp>)>,
        reply: Reply<DownloadFile>,
    },
    /// A download waits for something that is not its source's to give, counting nothing: a free
    /// connection of its account (RD-1600-09), the drive of its folder (RD-1630-04).
    WaitUncounted {
        id: DownloadId,
        failure: rd_core::Failure,
        until: Timestamp,
        reply: Reply<DownloadFile>,
    },
}
