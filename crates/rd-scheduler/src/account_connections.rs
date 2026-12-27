//! What the queue does with a file that found no free connection of its account (RD-1600-09,
//! RD-1690-02).
//!
//! A hoster may limit an account's connections rather than its downloads, and says so only by
//! refusing one more with `503`. The account's files share the connections one by one
//! (`rd_http::AccountGates`): a file is resolved only once a seat is kept for it, so that no link
//! is made that cannot be used, and its chunks take further ones as they become free. Here the
//! file goes back to the queue: it waits without spending an attempt, and its link is kept for
//! the next one (`account_links.rs`), also where the refusal does count as an attempt.

use rd_core::{DownloadFile, Failure, FailureKind, SignedDuration, Timestamp};
use rd_http::CONNECTIONS_FULL_CODE;

use crate::SchedulerHandle;

/// Whether `failure` may be the account's connection limit: a `503`, or a provider's own answer
/// that too many connections are open (RD-1630-08).
fn says_connections_full(failure: &Failure) -> bool {
    failure.code.as_deref() == Some(rd_http::CODE_TOO_MANY_CONNECTIONS)
        || failure
            .params
            .get("status")
            .is_some_and(|status| status.starts_with("503"))
}

impl SchedulerHandle {
    /// Whether `failure` only says that `file` has no connection now: a refusal while the
    /// account's connections are in use, or none became free. Then the file waits for one
    /// without spending an attempt, and this answers `true`.
    pub(crate) async fn waits_for_connection(
        &self,
        file: &DownloadFile,
        failure: &Failure,
    ) -> anyhow::Result<bool> {
        let Some(account) = file.account_id else {
            return Ok(false);
        };
        let refused = says_connections_full(failure);
        if !refused && failure.code.as_deref() != Some(CONNECTIONS_FULL_CODE) {
            return Ok(false);
        }
        // Whatever becomes of the attempt, the link was not used up: a disturbance at the hoster
        // costs no further one.
        self.account_links.keep(file.id);
        let Some(wait) = self.account_gates.turned_away(account, file.id, refused) else {
            return Ok(false);
        };
        tracing::warn!(
            code = CONNECTIONS_FULL_CODE,
            download_id = %file.id,
            account_id = %account,
            "the account has no free connection; the file waits for one"
        );
        // Rounded up: asked before the account's pause ends, the file would only wait again.
        let seconds = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
        let waiting = Failure::coded(
            FailureKind::RateLimited {
                retry_after_seconds: Some(seconds),
            },
            CONNECTIONS_FULL_CODE,
            "Every connection of the account is in use; the download starts when one is free.",
        );
        let until =
            Timestamp::now() + SignedDuration::from_secs(i64::try_from(seconds).unwrap_or(60));
        self.database
            .wait_uncounted(file.id, waiting, until)
            .await?;
        Ok(true)
    }

    /// The way of `file`'s connections to its account's seats; `None` without an account.
    pub(crate) fn account_gate(&self, file: &DownloadFile) -> Option<rd_http::AccountGate> {
        file.account_id
            .map(|account| self.account_gates.gate(account, file.id))
    }

    /// The connections of every account used so far, for the diagnostics: ids and numbers.
    #[must_use]
    pub fn account_connections(&self) -> Vec<rd_http::AccountConnectionsReport> {
        self.account_gates.report()
    }
}
