//! The queue as the cards below the list show it: packages counted once, and only the bytes that
//! are to be fetched.

use std::collections::{HashMap, HashSet};

use rd_api_core::dto::{QueueOverview, QueueStateCounts};
use rd_core::{DownloadId, DownloadState, PackageId};
use rd_db::QueueRow;

use super::summary::byte_count;

/// Where a file or a package counts. The order is the rule for a package: the first class one of
/// its files is in is the package's own.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Class {
    Active,
    Queued,
    Paused,
    Blocked,
    Failed,
    Seeding,
    Completed,
}

impl Class {
    /// `None` for a file held back: it is no work until its turn comes.
    fn of(state: DownloadState) -> Option<Self> {
        Some(match state {
            DownloadState::Resolving
            | DownloadState::Downloading
            | DownloadState::Verifying
            | DownloadState::Repairing
            | DownloadState::Extracting => Self::Active,
            DownloadState::Queued | DownloadState::RetryWait => Self::Queued,
            DownloadState::Paused => Self::Paused,
            DownloadState::Blocked => Self::Blocked,
            DownloadState::Failed | DownloadState::Cancelled => Self::Failed,
            DownloadState::Seeding => Self::Seeding,
            DownloadState::Completed => Self::Completed,
            DownloadState::Skipped => return None,
        })
    }

    fn count(self, counts: &mut QueueStateCounts) {
        let field = match self {
            Self::Active => &mut counts.active,
            Self::Queued => &mut counts.queued,
            Self::Paused => &mut counts.paused,
            Self::Blocked => &mut counts.blocked,
            Self::Failed => &mut counts.failed,
            Self::Seeding => &mut counts.seeding,
            Self::Completed => &mut counts.completed,
        };
        *field = field.saturating_add(1);
    }
}

/// Bytes of the files that are to be fetched; `remaining` is `None` once a size is unknown.
struct Bytes {
    committed: u64,
    remaining: Option<u64>,
}

impl Bytes {
    fn add(&mut self, row: &QueueRow) {
        let committed = row.figures.committed_bytes.get();
        self.committed = self.committed.saturating_add(committed);
        // What has arrived whole has nothing left, whatever its source had announced.
        let left = if row.figures.state == DownloadState::Completed {
            Some(0)
        } else {
            super::summary::remaining_of(&row.figures)
        };
        self.remaining = self
            .remaining
            .zip(left)
            .map(|(sum, left)| sum.saturating_add(left));
    }
}

/// Counts the queue. `held_by_reconnect` names the files a running reconnect has paused: they go
/// on by themselves and count as waiting (RD-1640-08).
pub(crate) fn queue_overview(
    rows: &[QueueRow],
    held_by_reconnect: &HashSet<DownloadId>,
) -> QueueOverview {
    let mut packages: HashMap<PackageId, Vec<&QueueRow>> = HashMap::new();
    for row in rows {
        packages.entry(row.package_id).or_default().push(row);
    }
    let mut overview = QueueOverview::default();
    let mut bytes = Bytes {
        committed: 0,
        remaining: Some(0),
    };
    for files in packages.values() {
        count_package(files, held_by_reconnect, &mut overview, &mut bytes);
    }
    overview.committed_bytes = byte_count(bytes.committed);
    overview.remaining_bytes = bytes.remaining.map(byte_count);
    overview.total_bytes = bytes
        .remaining
        .map(|remaining| byte_count(bytes.committed.saturating_add(remaining)));
    overview
}

fn count_package(
    files: &[&QueueRow],
    held_by_reconnect: &HashSet<DownloadId>,
    overview: &mut QueueOverview,
    bytes: &mut Bytes,
) {
    let payload_complete = files.iter().all(|file| {
        file.recovery
            || matches!(
                file.figures.state,
                DownloadState::Completed | DownloadState::Skipped
            )
    });
    // A package with nothing but files held back has nothing left to wait for.
    let mut package = Class::Completed;
    for file in files {
        let state = file.figures.state;
        // Repair data nobody asked for: the row in the list does not call it an error either
        // (RD-107-10), and its bytes were never owed.
        let unneeded = payload_complete
            && file.recovery
            && matches!(state, DownloadState::Failed | DownloadState::Blocked);
        let class = if unneeded {
            Some(Class::Completed)
        } else if state == DownloadState::Paused && held_by_reconnect.contains(&file.figures.id) {
            Some(Class::Queued)
        } else {
            Class::of(state)
        };
        let Some(class) = class else {
            overview.held_back_files = overview.held_back_files.saturating_add(1);
            continue;
        };
        class.count(&mut overview.files);
        package = package.min(class);
        if !unneeded && state != DownloadState::Cancelled && !is_replaced(file, files) {
            bytes.add(file);
        }
    }
    package.count(&mut overview.packages);
}

/// Whether a mirror gave up and another link of its group brings, or brought, the same file.
fn is_replaced(file: &QueueRow, files: &[&QueueRow]) -> bool {
    file.figures.state == DownloadState::Failed
        && file.mirror_group.is_some()
        && files.iter().any(|other| {
            other.mirror_group == file.mirror_group
                && !matches!(
                    other.figures.state,
                    DownloadState::Failed | DownloadState::Cancelled | DownloadState::Skipped
                )
        })
}

#[cfg(test)]
#[path = "overview_tests.rs"]
mod tests;
