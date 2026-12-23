//! A download that waits without an attempt being counted.
//!
//! For a free connection of its account (RD-1600-09).
//! A hoster that limits an account's connections refuses a further file's link with `503`
//! while the account's other files hold them all. That file never got its turn, so it waits in
//! `retry_wait` without counting an attempt or a limit wait: neither budget runs out while the
//! account's own downloads are busy, and the scheduler takes it up as soon as a connection is
//! free.
//!
//! For the drive of its folder (RD-1630-04). That one is missing for as long as it takes
//! somebody to mount it, which says nothing about the source: the file waits however long it is,
//! and has all its attempts left afterwards.

use anyhow::{Context, Result};
use rd_core::{DownloadFile, DownloadId, DownloadState, EventKind, Failure, Timestamp};
use sqlx::Connection;

use crate::{
    error::StoreError,
    writer::{Writer, insert_event},
};

impl Writer {
    /// Puts `id` into `retry_wait` until `until` with `failure` as its reason, counting
    /// nothing.
    pub(crate) async fn wait_uncounted(
        &mut self,
        id: DownloadId,
        failure: Failure,
        until: Timestamp,
    ) -> Result<DownloadFile> {
        let current = crate::models::get_download_from_connection(&mut self.connection, id)
            .await?
            .context(StoreError::not_found("download not found"))?;
        // A missing drive is noticed before the row leaves the queue, and again when the file is
        // about to be put in its place.
        if !current.state.is_working()
            && !matches!(
                current.state,
                DownloadState::Queued | DownloadState::RetryWait
            )
        {
            anyhow::bail!(StoreError::wrong_state(
                "only a download that is starting or running waits"
            ));
        }
        // The same boundary `record_failure` is: no signed URL, cookie or token reaches the
        // row or the event.
        let failure = rd_core::redact_failure(failure);
        let next = DownloadState::RetryWait;
        let event = rd_core::EventEnvelope::new(
            EventKind::DownloadState,
            serde_json::json!({ "download_id": id, "state": next, "failure": failure }),
        );
        let mut transaction = self.connection.begin().await?;
        sqlx::query(
            "UPDATE downloads SET state = ?, next_retry_at = ?, last_error_json = ?, \
             updated_at = ? WHERE id = ?",
        )
        .bind(next.to_string())
        .bind(until)
        .bind(serde_json::to_string(&failure)?)
        .bind(event.occurred_at)
        .bind(id.to_string())
        .execute(&mut *transaction)
        .await?;
        insert_event(&mut transaction, &event).await?;
        transaction.commit().await?;
        let _ = self.events.send(event);
        self.settle_package_after_download(current.package_id)
            .await?;
        crate::models::get_download_from_connection(&mut self.connection, id)
            .await?
            .context("download disappeared while it waited")
    }
}
