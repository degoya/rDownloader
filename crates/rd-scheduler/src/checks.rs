//! The check of a fetched file, apart from its download (RD-1790-02).
//!
//! Reading a large file back for its checksum takes minutes on a slow disk, and nothing is
//! fetched meanwhile. So the file gives its download place back when its check begins, and the
//! next one starts. Two things bound that:
//!
//! - **A few check places** ([`CHECK_PLACES`]). A file gives its download place back only once it
//!   has a check place; with none free it keeps both waiting. A disk that checks more slowly than
//!   the line delivers therefore slows the queue down instead of piling up unchecked files.
//! - **The stop mark** ("stop after this file"). Once only checks stand between the mark and its
//!   target being done, no further file starts ([`Checks::hold_for_stop_mark`]), and the last file
//!   before the mark keeps its place.
//!
//! What a running file holds -- its provider's permit, its account's seat, the slot of its kind --
//! never leaves the task the dispatch pass spawned for it: that task drops it when
//! [`CheckedFiles`] says the place was given back, or with the end of the attempt. The file itself
//! stays in the active set to the end, so nothing else touches it during its check.

use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use rd_core::{DownloadId, DownloadState};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::{SchedulerHandle, StopReason, active::ActiveState};

/// How many files are checked at once. Two, so that a small file need not wait for a large one;
/// more would only make a disk jump between them.
pub(crate) const CHECK_PLACES: usize = 2;

/// How often a file whose stop was no cancellation looks whether one followed.
const CANCEL_POLL: Duration = Duration::from_millis(250);

/// The check places, and whether the queue waits for one before its stop mark.
pub(crate) struct Checks {
    places: Semaphore,
    at_stop_mark: AtomicBool,
    /// How many checks may go to their end; a test closes it to hold them in the middle.
    #[cfg(test)]
    gate: Semaphore,
}

impl Default for Checks {
    fn default() -> Self {
        Self {
            places: Semaphore::new(CHECK_PLACES),
            at_stop_mark: AtomicBool::new(false),
            #[cfg(test)]
            gate: Semaphore::new(Semaphore::MAX_PERMITS),
        }
    }
}

impl Checks {
    /// Whether only running checks stand between the queue and its stop mark; the dispatch
    /// passes of this tick start nothing then.
    pub(crate) fn hold_for_stop_mark(&self, held: bool) {
        self.at_stop_mark.store(held, Ordering::Release);
    }

    pub(crate) fn held_for_stop_mark(&self) -> bool {
        self.at_stop_mark.load(Ordering::Acquire)
    }

    /// Every check stops after it began, until the test lets one go on.
    #[cfg(test)]
    pub(crate) fn hold_all(&self) {
        self.gate.forget_permits(Semaphore::MAX_PERMITS);
    }

    /// Lets `count` held checks go on to their end.
    #[cfg(test)]
    pub(crate) fn let_go(&self, count: usize) {
        self.gate.add_permits(count);
    }

    #[cfg(test)]
    pub(crate) fn free_places(&self) -> usize {
        self.places.available_permits()
    }
}

/// The running files whose check has begun, as part of the active set.
#[derive(Default)]
pub(crate) struct CheckedFiles {
    /// Tells the task of a running file to let go of what it holds.
    place_back: HashMap<DownloadId, CancellationToken>,
    /// Files being checked, and whether each gave its place back.
    checking: HashMap<DownloadId, bool>,
}

impl CheckedFiles {
    /// `id` started; its task waits for `place_back`.
    pub(crate) fn started(&mut self, id: DownloadId, place_back: CancellationToken) {
        self.place_back.insert(id, place_back);
    }

    /// The attempt on `id` ended.
    pub(crate) fn ended(&mut self, id: &DownloadId) {
        self.place_back.remove(id);
        self.checking.remove(id);
    }

    /// How many running files no longer take a download place.
    pub(crate) fn without_a_place(&self) -> usize {
        self.checking.values().filter(|given| **given).count()
    }

    /// The files being checked.
    pub(crate) fn ids(&self) -> HashSet<DownloadId> {
        self.checking.keys().copied().collect()
    }
}

impl ActiveState {
    /// The check of `id` began: it takes no place any more, unless `keeps_place`.
    fn check_began(&mut self, id: DownloadId, keeps_place: bool) {
        // A file nobody dispatched (a test, the recovery cases) holds nothing.
        let Some(place_back) = self.checks.place_back.get(&id) else {
            return;
        };
        if self.checks.checking.contains_key(&id) {
            return;
        }
        if !keeps_place {
            place_back.cancel();
            self.exempt.remove(&id);
            self.pooled.remove(&id);
            self.host.finished(&id);
        }
        self.checks.checking.insert(id, !keeps_place);
    }
}

impl SchedulerHandle {
    /// Runs `check`, the reading of `id`'s whole file, at a check place; the file's download
    /// place is free meanwhile. `None` when the download was cancelled or the service stops
    /// before the check is done. A pause does not end it, as it never did: the file is complete,
    /// and going back would ask its host for the link once more.
    ///
    /// The caller must not wait for a folder's turn ([`crate::places`]) inside `check`: a holder
    /// of that turn may be waiting for a check place.
    pub(crate) async fn at_a_check_place<T>(
        &self,
        id: DownloadId,
        check: impl Future<Output = T>,
    ) -> Option<T> {
        let checked = async {
            // Never closed, so this only ever waits.
            let _place = self.checks.places.acquire().await;
            self.give_place_back(id).await;
            #[cfg(test)]
            self.checks
                .gate
                .acquire()
                .await
                .expect("never closed")
                .forget();
            check.await
        };
        tokio::select! {
            biased;
            () = self.check_is_ended(id) => None,
            value = checked => Some(value),
        }
    }

    /// Records the end [`Self::at_a_check_place`] answered `None` for. A service that stops
    /// leaves the row as it is, and the next start queues it again.
    pub(crate) async fn record_ended_check(&self, id: DownloadId) -> anyhow::Result<()> {
        if self.is_cancelled(id).await {
            self.database
                .transition_download(id, DownloadState::Cancelled)
                .await?;
        }
        Ok(())
    }

    async fn is_cancelled(&self, id: DownloadId) -> bool {
        self.active.lock().await.reasons.get(&id) == Some(&StopReason::Cancelled)
    }

    async fn check_is_ended(&self, id: DownloadId) {
        let token = self.active.lock().await.tokens.get(&id).cloned();
        let Some(token) = token else {
            return std::future::pending().await;
        };
        token.cancelled().await;
        while !self.shutdown.is_cancelled() && !self.is_cancelled(id).await {
            tokio::time::sleep(CANCEL_POLL).await;
        }
    }

    async fn give_place_back(&self, id: DownloadId) {
        // Asked before the place is free: the pass that finds it must not start the file behind
        // the mark.
        let keeps_place = match self.only_checks_before_stop_mark(id).await {
            Ok(last) => last,
            Err(error) => {
                tracing::warn!(%error, download_id = %id, "the stop mark was not read; the file keeps its place");
                true
            }
        };
        self.active.lock().await.check_began(id, keeps_place);
    }
}
