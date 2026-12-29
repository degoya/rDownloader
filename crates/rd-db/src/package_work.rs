//! The signal that a piece of a finished package's work ended (RD-1730-05).
//!
//! What a package still waits for is recorded in several tables, and most of their writes send no
//! event a listener could go by. The writer says here that one of them was written, and the
//! post-processing service that it let go of a package. The signal carries no answer: whoever
//! waits on it asks the store again.

use std::sync::{Arc, Mutex, PoisonError};

use rd_core::DownloadId;

use tokio::sync::watch;

/// Removed files kept for [`PackageWork::take_removed`] when nobody asks for them.
const REMOVED_KEPT: usize = 10_000;

/// Shared by the writer and every [`crate::Database`] handle.
#[derive(Clone)]
pub(crate) struct PackageWork {
    ended: Arc<watch::Sender<u64>>,
    /// The files [`crate::Database::remove_finished_package`] removed since they were last taken.
    removed: Arc<Mutex<Vec<DownloadId>>>,
}

impl Default for PackageWork {
    fn default() -> Self {
        Self {
            ended: Arc::new(watch::Sender::new(0)),
            removed: Arc::default(),
        }
    }
}

impl PackageWork {
    pub(crate) fn ended(&self) {
        self.ended
            .send_modify(|count| *count = count.wrapping_add(1));
    }

    pub(crate) fn watch(&self) -> watch::Receiver<u64> {
        self.ended.subscribe()
    }

    pub(crate) fn note_removed(&self, files: &[DownloadId]) {
        let mut removed = self.removed.lock().unwrap_or_else(PoisonError::into_inner);
        removed.extend_from_slice(files);
        let excess = removed.len().saturating_sub(REMOVED_KEPT);
        removed.drain(..excess);
    }

    pub(crate) fn take_removed(&self) -> Vec<DownloadId> {
        std::mem::take(&mut *self.removed.lock().unwrap_or_else(PoisonError::into_inner))
    }
}
