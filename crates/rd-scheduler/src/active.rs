//! The files running right now, and how the global `max_active_files` limit counts them.

use std::collections::{HashMap, HashSet};

use rd_core::{DownloadId, DownloadKind};
use tokio::sync::OwnedSemaphorePermit;
use tokio_util::sync::CancellationToken;

use crate::{StopReason, host_wait::HostAdmission, move_holds::MoveHolds, runner::KindSlot};

/// What a running transfer holds outside its `active` entry: its provider permit, its account
/// connection seat and its external runner slot.
///
/// Kept in the active set so the worker can let them go as soon as the bytes have arrived,
/// before verification starts. The file keeps its active token until the attempt ends, so a
/// removal or a move still waits for verification and promotion, but the next download no
/// longer waits behind a checksum.
pub(crate) struct DownloadLease {
    _provider_permit: Option<OwnedSemaphorePermit>,
    _account_seat: Option<rd_http::StartingFile>,
    _kind_permit: Option<KindSlot>,
}

impl DownloadLease {
    pub(crate) fn new(
        provider_permit: Option<OwnedSemaphorePermit>,
        account_seat: Option<rd_http::StartingFile>,
        kind_permit: Option<KindSlot>,
    ) -> Self {
        Self {
            _provider_permit: provider_permit,
            _account_seat: account_seat,
            _kind_permit: kind_permit,
        }
    }
}

#[derive(Default)]
pub(crate) struct ActiveState {
    pub(crate) tokens: HashMap<DownloadId, CancellationToken>,
    pub(crate) reasons: HashMap<DownloadId, StopReason>,
    /// Running files whose runner does not count against `max_active_files`.
    pub(crate) exempt: HashSet<DownloadId>,
    /// Running files of kinds whose files share one `max_active_files` slot (RD-130-22).
    pub(crate) pooled: HashMap<DownloadId, DownloadKind>,
    /// Files whose transfer finished and whose verification still runs in the worker. They
    /// keep their token, but no longer take a `max_active_files` place.
    pub(crate) released: HashSet<DownloadId>,
    /// The provider, account and runner permits a running transfer still holds.
    pub(crate) leases: HashMap<DownloadId, DownloadLease>,
    /// Idle files a reset, a removal or a discard is working on, with how many of them at
    /// once. The dispatcher skips them, and only the hold's own end counts down: a stop reason
    /// could be taken out by a resume or another call's `release_stop_guard` in the middle of
    /// the work (re-audit 1.9.1, RA-TR-02).
    pub(crate) held: HashMap<DownloadId, usize>,
    /// The files a package move is carrying (RD-1620-08); each hold ends with its value.
    pub(crate) moving: MoveHolds,
    /// HTTP files still on their way to their host's connections, and queued ones waiting for
    /// a free connection (RD-1130-02).
    pub(crate) host: HostAdmission,
}

impl ActiveState {
    /// Whether a dispatch pass has to leave `id` alone: it runs, it is being stopped, or a
    /// reset, a removal or a package move holds it.
    pub(crate) fn untouchable(&self, id: &DownloadId) -> bool {
        self.tokens.contains_key(id)
            || self.reasons.contains_key(id)
            || self.held.contains_key(id)
            || self.moving.contains(id)
    }

    /// Lets go of one hold on `id`; the last one lets the dispatcher back at it.
    pub(crate) fn release_hold(&mut self, id: &DownloadId) {
        if let Some(count) = self.held.get_mut(id) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.held.remove(id);
            }
        }
    }

    /// Running files as `max_active_files` counts them: exempt ones not at all, the files
    /// of a pooled kind once for the kind, and files already verifying not at all.
    pub(crate) fn counted(&self) -> usize {
        let kinds: HashSet<_> = self.pooled.values().collect();
        self.tokens
            .len()
            .saturating_sub(self.exempt.len() + self.pooled.len() + self.released.len())
            + kinds.len()
    }

    /// Lets go of everything a transfer held while it was moving bytes, keeping the active
    /// token for the verification and promotion that follow in the same worker.
    pub(crate) fn release_download(&mut self, id: &DownloadId) -> Option<DownloadLease> {
        if self.tokens.contains_key(id) {
            self.released.insert(*id);
            self.exempt.remove(id);
            self.pooled.remove(id);
            self.host.finished(id);
        }
        self.leases.remove(id)
    }

    /// Forgets a released file once its attempt has ended.
    pub(crate) fn forget_released(&mut self, id: &DownloadId) {
        self.released.remove(id);
    }

    /// Whether one more file may start under a global limit of `limit`. A file of a pooled
    /// kind that already runs joins that kind's slot and needs no place of its own.
    pub(crate) fn admits(
        &self,
        kind: DownloadKind,
        exempt: bool,
        pooled: bool,
        limit: usize,
    ) -> bool {
        exempt
            || (pooled && self.pooled.values().any(|running| *running == kind))
            || self.counted() < limit
    }
}

impl crate::SchedulerHandle {
    /// Attaches the provider, account and runner permits to a download that claimed its place.
    pub(crate) async fn install_download_lease(&self, id: DownloadId, lease: DownloadLease) {
        self.active.lock().await.leases.insert(id, lease);
    }

    /// Gives the download slot back before checksum verification, so the next queued file may
    /// start while this one is still being verified and promoted.
    pub(crate) async fn release_download_slot(&self, id: DownloadId) {
        let lease = {
            let mut active = self.active.lock().await;
            active.release_download(&id)
        };
        drop(lease);
    }
}

#[cfg(test)]
mod tests {
    use rd_core::{DownloadId, DownloadKind};
    use tokio::sync::Semaphore;
    use tokio_util::sync::CancellationToken;

    use super::{ActiveState, DownloadLease};

    fn start(active: &mut ActiveState, kind: DownloadKind, exempt: bool, pooled: bool) {
        let id = DownloadId::new();
        active.tokens.insert(id, CancellationToken::new());
        if exempt {
            active.exempt.insert(id);
        } else if pooled {
            active.pooled.insert(id, kind);
        }
    }

    #[test]
    fn ordinary_files_each_take_a_place() {
        let mut active = ActiveState::default();
        start(&mut active, DownloadKind::Http, false, false);
        start(&mut active, DownloadKind::Http, false, false);
        assert_eq!(active.counted(), 2);
        assert!(active.admits(DownloadKind::Http, false, false, 3));
        assert!(!active.admits(DownloadKind::Http, false, false, 2));
    }

    /// RD-130-22: the files of one connection pool are one transfer.
    #[test]
    fn the_files_of_a_pooled_kind_share_one_place() {
        let mut active = ActiveState::default();
        start(&mut active, DownloadKind::Http, false, false);
        start(&mut active, DownloadKind::Usenet, false, true);
        start(&mut active, DownloadKind::Usenet, false, true);
        start(&mut active, DownloadKind::Usenet, false, true);
        assert_eq!(active.counted(), 2, "one HTTP file and the Usenet pool");
        // The limit is reached, yet another Usenet file joins the running ones ...
        assert!(active.admits(DownloadKind::Usenet, false, true, 2));
        // ... while an HTTP file waits, as it would behind any other transfer.
        assert!(!active.admits(DownloadKind::Http, false, false, 2));
    }

    #[test]
    fn the_first_file_of_a_pooled_kind_needs_a_place() {
        let mut active = ActiveState::default();
        start(&mut active, DownloadKind::Http, false, false);
        start(&mut active, DownloadKind::Http, false, false);
        assert!(!active.admits(DownloadKind::Usenet, false, true, 2));
        assert!(active.admits(DownloadKind::Usenet, false, true, 3));
    }

    /// RA-TR-02: two holds on one row end only with the second, and nothing else lifts them.
    #[test]
    fn a_hold_ends_with_its_last_holder() {
        let mut active = ActiveState::default();
        let id = DownloadId::new();
        *active.held.entry(id).or_default() += 1;
        *active.held.entry(id).or_default() += 1;
        active.reasons.remove(&id);
        assert!(
            active.untouchable(&id),
            "a lost stop reason does not end a hold"
        );
        active.release_hold(&id);
        assert!(active.untouchable(&id), "one holder is still at work");
        active.release_hold(&id);
        assert!(!active.untouchable(&id));
        active.release_hold(&id);
        assert!(
            active.held.is_empty(),
            "a stray release leaves nothing behind"
        );
    }

    #[test]
    fn exempt_files_take_no_place() {
        let mut active = ActiveState::default();
        start(&mut active, DownloadKind::Record, true, false);
        start(&mut active, DownloadKind::Record, true, false);
        assert_eq!(active.counted(), 0);
        assert!(active.admits(DownloadKind::Record, true, false, 0));
        assert!(active.admits(DownloadKind::Http, false, false, 1));
    }

    #[test]
    fn a_file_set_to_verify_frees_its_place_and_its_permits() {
        let mut active = ActiveState::default();
        let id = DownloadId::new();
        active.tokens.insert(id, CancellationToken::new());
        let semaphore = std::sync::Arc::new(Semaphore::new(1));
        let permit = std::sync::Arc::clone(&semaphore)
            .try_acquire_owned()
            .expect("a free permit");
        active
            .leases
            .insert(id, DownloadLease::new(Some(permit), None, None));
        assert_eq!(active.counted(), 1);
        assert!(!active.admits(DownloadKind::Http, false, false, 1));

        let lease = active.release_download(&id);
        assert_eq!(active.counted(), 0);
        assert!(active.admits(DownloadKind::Http, false, false, 1));
        assert!(active.untouchable(&id), "the worker still owns the file");
        drop(lease);
        assert_eq!(
            semaphore.available_permits(),
            1,
            "the provider permit is free for the next download"
        );
    }

    #[test]
    fn releasing_a_pooled_file_leaves_the_running_pool_counted() {
        let mut active = ActiveState::default();
        let first = DownloadId::new();
        let second = DownloadId::new();
        for id in [first, second] {
            active.tokens.insert(id, CancellationToken::new());
            active.pooled.insert(id, DownloadKind::Usenet);
        }
        assert_eq!(active.counted(), 1);
        active.release_download(&first);
        assert_eq!(active.counted(), 1);
        assert!(active.admits(DownloadKind::Usenet, false, true, 1));
        active.release_download(&second);
        assert_eq!(active.counted(), 0);
    }
}
