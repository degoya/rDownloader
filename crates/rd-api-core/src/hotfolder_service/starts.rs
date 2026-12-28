//! The dropped containers whose links start once their check is over (#66).
//!
//! Starting a link needs the whole application, which is assembled after the watchers; so the sink
//! only names the batches here, and `rd-api-intake`'s `hotfolder_autostart` follows them. A file
//! that lands before that follower runs waits in the channel.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex, PoisonError},
};

use rd_core::{BatchId, LinkCandidate};
use tokio::sync::mpsc;

use crate::link_check_service::CompletedBatches;

/// One dropped container, on its way through the link check.
pub struct ContainerStart {
    /// Followed before the check began, so a check that is over at once is heard.
    pub completed: CompletedBatches,
    pub batches: HashSet<BatchId>,
}

#[derive(Clone)]
pub(super) struct ContainerStarts {
    sender: mpsc::UnboundedSender<ContainerStart>,
    receiver: Arc<Mutex<Option<mpsc::UnboundedReceiver<ContainerStart>>>>,
}

impl Default for ContainerStarts {
    fn default() -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        Self {
            sender,
            receiver: Arc::new(Mutex::new(Some(receiver))),
        }
    }
}

impl ContainerStarts {
    pub(super) fn follow(&self) -> Option<mpsc::UnboundedReceiver<ContainerStart>> {
        self.receiver
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// Hands the links of one container over; `completed` is `None` where the folder's switch is
    /// off, and then nothing happens.
    pub(super) fn after_check(
        &self,
        completed: Option<CompletedBatches>,
        candidates: &[LinkCandidate],
    ) {
        let Some(completed) = completed else { return };
        let batches: HashSet<BatchId> = candidates.iter().map(|link| link.batch_id).collect();
        if !batches.is_empty() {
            // Nobody follows only while the service stops; the links stay in the LinkGrabber.
            let _ = self.sender.send(ContainerStart { completed, batches });
        }
    }
}
