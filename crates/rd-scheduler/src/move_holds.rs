//! The files a package move is carrying right now (RD-1620-08).
//!
//! A move and an attempt on the same file must not overlap: one would replace the `.part` the
//! other has open. The dispatcher leaves a file with a [`MoveHold`] alone, and so do a reset and
//! a removal; the move in turn takes a hold only on a file nobody works on.
//!
//! One hold covers one file for the time that file takes, never the package: a move that always
//! fails lets go of every file it could not carry. The hold is a value that lets go when it is
//! dropped, so an error, an ended task or a panic cannot leave one behind, and it lives in
//! memory only, so a new process starts without any.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use rd_core::DownloadId;

/// The held files. Taken and asked under the lock of [`crate::active::ActiveState`], which holds
/// this; its own lock is there so that a drop, which cannot wait, can let go.
#[derive(Clone, Default)]
pub(crate) struct MoveHolds(Arc<Mutex<HashSet<DownloadId>>>);

impl MoveHolds {
    fn files(&self) -> MutexGuard<'_, HashSet<DownloadId>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn contains(&self, id: &DownloadId) -> bool {
        self.files().contains(id)
    }

    /// Holds `id`; `None` when a move holds it already.
    pub(crate) fn take(&self, id: DownloadId) -> Option<MoveHold> {
        self.files().insert(id).then(|| MoveHold {
            holds: self.clone(),
            id,
        })
    }
}

/// One file held for its move, until this is dropped.
#[must_use]
pub(crate) struct MoveHold {
    holds: MoveHolds,
    id: DownloadId,
}

impl Drop for MoveHold {
    fn drop(&mut self) {
        self.holds.files().remove(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use rd_core::DownloadId;

    use super::MoveHolds;

    #[test]
    fn a_hold_is_one_files_and_ends_with_its_value() {
        let holds = MoveHolds::default();
        let (id, other) = (DownloadId::new(), DownloadId::new());
        let hold = holds.take(id).expect("free");
        assert!(holds.contains(&id) && !holds.contains(&other));
        assert!(holds.take(id).is_none(), "held twice");
        assert!(holds.contains(&id), "the refused second hold let go");
        drop(hold);
        assert!(!holds.contains(&id));
    }

    #[test]
    fn a_panic_lets_go() {
        let holds = MoveHolds::default();
        let id = DownloadId::new();
        let panicking = holds.clone();
        let ended = std::thread::spawn(move || {
            let _hold = panicking.take(id).expect("free");
            panic!("the move panicked");
        })
        .join();
        assert!(ended.is_err());
        assert!(!holds.contains(&id));
    }
}
