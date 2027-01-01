//! What the cards below the download list say: packages, their files and the bytes wanted.

use serde::Serialize;
use utoipa::ToSchema;

/// The queue counted the way a reader counts it: whole packages first, then their files.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, ToSchema)]
pub struct QueueOverview {
    /// Every package once, under the first of these that one of its files is in: active, queued,
    /// paused, blocked, failed, seeding, completed.
    pub packages: QueueStateCounts,
    /// Every file that is to be fetched, and every one that was. A recovery volume that failed
    /// although nobody needed it counts as completed, as in the package's own row.
    pub files: QueueStateCounts,
    /// Files held back: a mirror standing by, a recovery volume fetched only for a repair. They
    /// are in no other figure here until their turn comes.
    pub held_back_files: u32,
    /// The size of everything that is to be fetched, what has arrived included; always
    /// `committed_bytes` plus `remaining_bytes`. Files held back or cancelled, and a failed
    /// mirror another one stands in for, are left out.
    ///
    /// `null` while one of these files has no known size: the sum would be a lower bound.
    pub total_bytes: Option<rd_core::ByteCount>,
    /// How much of it has arrived.
    pub committed_bytes: rd_core::ByteCount,
    /// How much is still missing, paused, blocked and failed files included; `null` with
    /// `total_bytes`.
    pub remaining_bytes: Option<rd_core::ByteCount>,
}

/// One count per state, each thing counted once.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, ToSchema)]
pub struct QueueStateCounts {
    /// Resolving, downloading, verifying, repairing or unpacking.
    pub active: u32,
    /// Waiting for its turn or its next attempt, or paused by a running reconnect.
    pub queued: u32,
    /// Paused by hand, by a schedule or by a rule; continues when it is resumed.
    pub paused: u32,
    /// Stopped by something outside the download, such as a full disk or a missing sign-in.
    pub blocked: u32,
    /// Failed or cancelled.
    pub failed: u32,
    /// Torrents that have arrived and are being shared.
    pub seeding: u32,
    /// Arrived, with everything that was to be done to it.
    pub completed: u32,
}
