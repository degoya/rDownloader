//! A download moved to another account that covers its hoster (RD-1540-01).
//!
//! The scheduler picks a download's account at each start among the accounts that cover its
//! hoster, and moves a file whose account ran into its limit for that hoster to the next one.
//! Both write here: the account, the resolver pin dropped with it (a pin names the old account's
//! plugin, which the new account's resolver is not) and, after an attempt, the failure and the
//! state the file waits in — without counting an attempt, since the file never got its turn.

use anyhow::{Context, Result, bail};
use rd_core::{AccountId, DownloadFile, DownloadId, DownloadState, EventKind, Failure, Timestamp};
use sqlx::Connection;

use crate::{
    error::StoreError,
    writer::{Writer, insert_event, rows_event},
};

impl Writer {
    /// Moves `id` to `account_id`. `after` is the failure that ended the attempt on the former
    /// account and, when every account is held, when the file tries again: the file then waits
    /// in `retry_wait` until then, else it is queued at once. Without `after` the file must be
    /// waiting for its start, and keeps its state.
    ///
    /// Refused for a download whose account was named by hand (`account_fixed`).
    pub(crate) async fn switch_account(
        &mut self,
        id: DownloadId,
        account_id: AccountId,
        after: Option<(Failure, Option<Timestamp>)>,
    ) -> Result<DownloadFile> {
        let current = crate::models::get_download_from_connection(&mut self.connection, id)
            .await?
            .context(StoreError::not_found("download not found"))?;
        let fixed: bool = sqlx::query_scalar("SELECT account_fixed FROM downloads WHERE id = ?")
            .bind(id.to_string())
            .fetch_one(&mut self.connection)
            .await?;
        if fixed {
            bail!(StoreError::wrong_state(
                "the download keeps the account it was given by hand"
            ));
        }
        let changed = current.account_id != Some(account_id);
        let now = Timestamp::now();
        let mut transaction = self.connection.begin().await?;
        let event = match after {
            Some((failure, retry_at)) => {
                // The same boundary `record_failure` is: no signed URL, cookie or token reaches
                // the row or the event.
                let failure = rd_core::redact_failure(failure);
                let next = if retry_at.is_some() {
                    DownloadState::RetryWait
                } else {
                    DownloadState::Queued
                };
                // The next account's try is no repetition; waiting for the same ones is one.
                let refused = retry_at.is_some()
                    && crate::hoster_tries::is_refusal(&mut transaction, &current, &failure)
                        .await?;
                sqlx::query(
                    "UPDATE downloads SET account_id = ?, state = ?, next_retry_at = ?, \
                     refused_tries = refused_tries + ?, last_error_json = ?, updated_at = ? \
                     WHERE id = ?",
                )
                .bind(account_id.to_string())
                .bind(next.to_string())
                .bind(retry_at)
                .bind(i64::from(refused))
                .bind(serde_json::to_string(&failure)?)
                .bind(now)
                .bind(id.to_string())
                .execute(&mut *transaction)
                .await?;
                rd_core::EventEnvelope::new(
                    EventKind::DownloadState,
                    serde_json::json!({ "download_id": id, "state": next, "failure": failure }),
                )
            }
            None => {
                if !matches!(
                    current.state,
                    DownloadState::Queued | DownloadState::RetryWait
                ) {
                    bail!(StoreError::wrong_state(
                        "only a download waiting for its start changes its account"
                    ));
                }
                sqlx::query("UPDATE downloads SET account_id = ?, updated_at = ? WHERE id = ?")
                    .bind(account_id.to_string())
                    .bind(now)
                    .bind(id.to_string())
                    .execute(&mut *transaction)
                    .await?;
                rows_event(&[id], serde_json::json!({ "account_id": account_id }))
            }
        };
        if changed {
            sqlx::query("DELETE FROM download_resolver_pins WHERE download_id = ?")
                .bind(id.to_string())
                .execute(&mut *transaction)
                .await?;
            // The validators describe the former account's answer; another service's address
            // carries its own. The size alone says whether the bytes on disk may be continued.
            sqlx::query("UPDATE downloads SET etag = NULL, last_modified = NULL WHERE id = ?")
                .bind(id.to_string())
                .execute(&mut *transaction)
                .await?;
        }
        insert_event(&mut transaction, &event).await?;
        transaction.commit().await?;
        let _ = self.events.send(event);
        crate::models::get_download_from_connection(&mut self.connection, id)
            .await?
            .context("download disappeared after its account changed")
    }
}
