//! The queue reads of the dispatch pass and of its supervision steps (RD-1560-20).
//!
//! Each is one query however many packages or files it names, and each is counted in the tests
//! ([`ReadLog`]): a pass with every counted place taken reads at most one narrow query, and a
//! supervision step reads as often with one package as with a thousand.

use anyhow::Result;
use rd_core::{DownloadFigures, DownloadFile, DownloadId, DownloadKind, DownloadState, PackageId};
use rd_db::dispatch_reads::{PackageGate, WindowFile};

use crate::SchedulerHandle;

/// Which read went to the database.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum QueueRead {
    /// The startable rows, whole.
    Startable,
    /// The startable rows of the kinds that may start beside a full limit.
    StartableBeside,
    /// The gates of the packages a pass or a step looks at.
    PackageGates,
    /// State and bytes of the running files, for their rates.
    RunningFigures,
    /// The download window's files and its record of what it paused.
    WindowFiles,
    WindowRecord,
    /// The destinations the storage roots are mapped from, the files on them, and the ids a
    /// block for one reason holds.
    Destinations,
    FilesAt,
    BlockedBy,
    /// The resolver version a file is pinned to, and the provider of its account: what the
    /// provider gate needs (RD-1630-01).
    ResolverPin,
    AccountProvider,
    /// What other packages have in the folder a set leaves (RD-1630-01).
    Neighbours,
    /// Not of the database but of a disk, which may hang: the folder of another package,
    /// resolved to compare it with that one.
    NeighbourFolder,
}

/// The reads in the order they went out; only in the tests.
#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct ReadLog(std::sync::Mutex<Vec<QueueRead>>);

#[cfg(test)]
impl ReadLog {
    fn note(&self, read: QueueRead) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(read);
    }

    /// The reads since the last call, which forgets them.
    pub(crate) fn take(&self) -> Vec<QueueRead> {
        std::mem::take(
            &mut *self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// How many of the reads since the last [`Self::take`] were `read`.
    pub(crate) fn count(&self, read: QueueRead) -> usize {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|noted| **noted == read)
            .count()
    }
}

impl SchedulerHandle {
    #[cfg_attr(not(test), allow(clippy::unused_self))]
    pub(crate) fn note_read(&self, read: QueueRead) {
        #[cfg(test)]
        self.reads.note(read);
        #[cfg(not(test))]
        let _ = read;
    }

    /// The rows a dispatch pass may start, read through the state index.
    pub(crate) async fn startable_downloads(&self) -> Result<Vec<DownloadFile>> {
        self.note_read(QueueRead::Startable);
        self.database.startable_downloads().await
    }

    /// The startable rows of `kinds` only, through the state and kind index.
    pub(crate) async fn startable_beside_the_limit(
        &self,
        kinds: &[DownloadKind],
    ) -> Result<Vec<DownloadFile>> {
        self.note_read(QueueRead::StartableBeside);
        self.database.startable_downloads_of_kinds(kinds).await
    }

    /// The gates of the packages `ids` names, with their categories' windows.
    pub(crate) async fn package_gates(&self, ids: &[PackageId]) -> Result<Vec<PackageGate>> {
        self.note_read(QueueRead::PackageGates);
        self.database.package_gates(ids).await
    }

    /// State and bytes of the files `ids` names.
    pub(crate) async fn running_figures(&self, ids: &[DownloadId]) -> Result<Vec<DownloadFigures>> {
        self.note_read(QueueRead::RunningFigures);
        self.database.download_figures_of(ids).await
    }

    /// The download window's view of the files `ids` names.
    pub(crate) async fn window_files(&self, ids: &[DownloadId]) -> Result<Vec<WindowFile>> {
        self.note_read(QueueRead::WindowFiles);
        self.database.window_files(ids).await
    }

    /// The download window's record of the files it paused, stored as a setting.
    pub(crate) async fn window_record(&self, key: &str) -> Result<Option<serde_json::Value>> {
        self.note_read(QueueRead::WindowRecord);
        self.database.get_setting(key).await
    }

    /// Every destination a package downloads to, once each.
    pub(crate) async fn package_destination_list(&self) -> Result<Vec<String>> {
        self.note_read(QueueRead::Destinations);
        self.database.package_destination_list().await
    }

    /// State and bytes of the files in `states` whose package downloads to one of
    /// `destinations`.
    pub(crate) async fn figures_at(
        &self,
        destinations: &[String],
        states: &[DownloadState],
    ) -> Result<Vec<DownloadFigures>> {
        self.note_read(QueueRead::FilesAt);
        self.database
            .download_figures_at(destinations, states)
            .await
    }

    /// The ids of the files a block for `reason` holds.
    pub(crate) async fn blocked_by(&self, reason: &str) -> Result<Vec<DownloadId>> {
        self.note_read(QueueRead::BlockedBy);
        self.database.downloads_blocked_by(reason).await
    }
}
