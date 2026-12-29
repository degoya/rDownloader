//! The stop at a hoster that asks programs to give up after a few refused tries (RD-1730-10).
//! Which hosters and how many tries: `retry/per_hoster.rs`; the count: `rd-db`'s `hoster_tries`.

use anyhow::Result;
use rd_core::{DownloadFile, Failure, Timestamp};

use crate::{SchedulerHandle, failures::hand_over, retry::per_hoster};

impl SchedulerHandle {
    /// Ends `file` when `failure` is the last refusal its hoster allows, however long the wait
    /// before the next try would be; `false` when the failure is recorded the usual way.
    pub(crate) async fn stops_at_hoster(
        &self,
        file: &DownloadFile,
        failure: &Failure,
    ) -> Result<bool> {
        if !failure.category.is_retryable() {
            return Ok(false);
        }
        let Some((hoster, tries)) = self.database.hoster_refusals(file, failure).await? else {
            return Ok(false);
        };
        if per_hoster::most_tries(&hoster).is_none_or(|most| tries < most) {
            return Ok(false);
        }
        // The account's other files still wait out the limit this answer named.
        if let Some(account) = file.account_id {
            self.hold_account_host(account, &file.source, failure, Timestamp::now());
        }
        crate::resolve_log::failed_after_last_try(file, failure, tries);
        let ended = per_hoster::tries_spent(failure.clone(), tries);
        if file.mirror_group.is_some() && crate::mirrors::hands_over(&ended, None) {
            hand_over(self, file, ended, None).await?;
        } else {
            self.database.record_failure(file.id, ended, None).await?;
        }
        Ok(true)
    }

    /// Puts back into the queue what 1.73 stopped although the hoster had not answered
    /// (RD-1740-06): run once at the start. The last of the counted tries says so, and nothing
    /// that stops today carries it; a file whose last try the hoster refused stays stopped.
    pub(crate) async fn resume_stopped_without_an_answer(&self) -> Result<()> {
        for candidate in self.database.auto_retry_candidates().await? {
            let file = &candidate.download;
            if !file
                .last_error
                .as_ref()
                .is_some_and(per_hoster::spent_without_an_answer)
                || self.group_moved_on(file).await?
            {
                continue;
            }
            if self
                .database
                .retry_failed_download(file.id)
                .await?
                .is_some()
            {
                tracing::info!(
                    download_id = %file.id,
                    "a download stopped although its hoster had not answered is queued again"
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "hoster_tries_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "hoster_tries_unanswered_tests.rs"]
mod unanswered_tests;
