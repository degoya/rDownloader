//! The files a reconnect paused, until it resumes them or somebody else decides (RD-1630-06).
//!
//! The reconnect remembered what it had paused and afterwards resumed whichever of those files
//! was `Paused`. A file somebody paused meanwhile looks the same, and went on against their
//! word. So the queue keeps the list: every pause and resume that is not the reconnect's own
//! takes its files out, and the reconnect resumes what is left.

use std::collections::HashSet;

use anyhow::Result;
use rd_core::{DownloadId, DownloadState};

use crate::SchedulerHandle;

impl SchedulerHandle {
    /// Pauses a running file for a reconnect. `false`, and nothing done, when it runs no more or
    /// somebody has stopped it already: that stop is theirs, not the reconnect's to undo.
    pub async fn pause_for_reconnect(&self, id: DownloadId) -> Result<bool> {
        // Held to the end, as in `pause`: of this pause and somebody's, one comes first.
        let mut pauses = self.reconnect_pauses.lock().await;
        if self.active.lock().await.reasons.contains_key(&id) {
            return Ok(false);
        }
        let runs = self.database.get_download(id).await?.is_some_and(|file| {
            matches!(
                file.state,
                DownloadState::Downloading | DownloadState::Resolving
            )
        });
        if !runs {
            return Ok(false);
        }
        pauses.insert(id);
        self.pause_file(id).await?;
        Ok(true)
    }

    /// Queues a file again that [`Self::pause_for_reconnect`] paused; `false` when somebody has
    /// paused or resumed it since, which stands.
    pub async fn resume_after_reconnect(&self, id: DownloadId) -> Result<bool> {
        // Held until the row is queued: a pause that comes now finds it so and pauses it.
        let mut pauses = self.reconnect_pauses.lock().await;
        if !pauses.remove(&id) {
            return Ok(false);
        }
        self.resume_file(id).await?;
        Ok(true)
    }

    /// The files a reconnect has paused and would resume.
    pub async fn reconnect_paused(&self) -> HashSet<DownloadId> {
        self.reconnect_pauses.lock().await.clone()
    }

    /// Leaves every file a reconnect paused as it is: the reconnect is over, or somebody has
    /// paused the whole queue.
    pub async fn keep_reconnect_pauses(&self) {
        self.reconnect_pauses.lock().await.clear();
    }
}
