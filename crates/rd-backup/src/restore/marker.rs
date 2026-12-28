//! What a restore writes down for the next start: the marker, and why a restored state was put
//! aside.

use rd_core::Timestamp;
use serde::{Deserialize, Serialize};

/// Where a restore stands.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Staged; the next start switches.
    Staged,
    /// Switched; the start that switched has not completed yet.
    Switched,
}

/// The marker: what is staged, and what a discard or a roll-back has to clean up.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PendingRestore {
    pub phase: Phase,
    pub staged_at: Timestamp,
    /// The archive's file name, for the interface.
    pub archive_name: String,
    /// When the backup was made, and by which version.
    pub backup_created_at: Timestamp,
    pub app_version: String,
    /// References this restore put into the secret store; removed again if it never starts.
    #[serde(default)]
    pub minted_secrets: Vec<String>,
    /// Which of [`super::user_files::USER_FILES`] the restore brings; [`super::cutover::stage`] fills it in.
    #[serde(default)]
    pub user_files: Vec<String>,
    /// The installation this replaces was one nobody had set up (RD-1720-06). If the restored one
    /// does not start, nothing of it is kept: nobody could sign in to look at it or discard it.
    #[serde(default)]
    pub of_new_installation: bool,
}

/// Why a restored state was put aside.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct FailedRestore {
    pub failed_at: Timestamp,
    pub reason: String,
    pub archive_name: Option<String>,
}
