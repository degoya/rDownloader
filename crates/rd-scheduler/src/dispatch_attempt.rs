//! One attempt on a file the dispatch pass started, and what has to follow it whatever the
//! attempt did; apart from `dispatch.rs` for its length (RD-1560-20).

use std::sync::Arc;

use anyhow::Result;
use rd_core::{DownloadState, Failure, FailureKind};
use tokio_util::sync::CancellationToken;

use crate::{ExternalRunner, SchedulerHandle, worker};

impl SchedulerHandle {
    /// One attempt on `file` and everything that has to follow it, whatever the attempt did.
    ///
    /// The attempt runs in a task of its own, so a panic in a worker or a runner ends that task
    /// and nothing else: the slot below is given back and the row is recorded as a failed
    /// attempt, where it used to keep its place in `active` and sit in `Downloading` until the
    /// next start (audit 1.9.1, TR-05).
    pub(super) async fn run_file(
        &self,
        file: rd_core::DownloadFile,
        cancellation: CancellationToken,
        runner: Option<Arc<dyn ExternalRunner>>,
    ) {
        self.package_traffic_before(&file);
        let attempt = {
            let scheduler = self.clone();
            let file = file.clone();
            tokio::spawn(async move { scheduler.attempt(&file, cancellation, runner).await })
        };
        let (result, panicked) = match attempt.await {
            Ok(result) => (result, false),
            Err(error) => (
                Err(anyhow::anyhow!(
                    "the download attempt ended abnormally: {error}"
                )),
                true,
            ),
        };
        if let Err(error) = &result {
            // With its causes: the top line of a request error is "error sending request",
            // and what went wrong sits further down (audit 1.9.1, TR-12).
            let message = format!("{error:#}");
            tracing::warn!(download_id = %file.id, error = %message, "download attempt failed");
            // Said rather than swallowed (RD-1560-06): an unread row's failure stays unrecorded.
            let current = self
                .database
                .get_download(file.id)
                .await
                .unwrap_or_else(|error| {
                    tracing::warn!(%error, download_id = %file.id, "a failed attempt was not read");
                    None
                });
            if let Some(current) = current
                && (current.state.is_working()
                    || (panicked
                    // A panic before the first transition left the row startable; without a
                    // recorded attempt the next pass would run into the same panic at once.
                    && matches!(
                        current.state,
                        DownloadState::Queued | DownloadState::RetryWait
                    )))
            {
                let failure = crate::failures::unreadable_secret(error).unwrap_or_else(|| {
                    Failure::new(
                        FailureKind::Transient {
                            retry_after_seconds: None,
                        },
                        message,
                    )
                });
                // The same way as a failure the runner reported: a mirror group hands its turn
                // on once the attempts are spent, where `record_failure` alone left the waiting
                // members `Skipped` until the next start (re-audit 1.9.1, RA-TR-01) — a missing
                // `yt-dlp` is an `Err`, not a `RunOutcome::Failed`.
                if let Err(error) = crate::failures::record_error(self, &current, failure).await {
                    // The token is dropped just below either way, so a lost write leaves the
                    // row in `Downloading`/`Resolving` with nothing running behind it, and
                    // `schedule_runnable` only ever looks at `Queued`/`RetryWait`. The entry
                    // is then dead until the next `recover_interrupted`; say so.
                    tracing::warn!(
                        %error,
                        download_id = %file.id,
                        "could not record the failure of a crashed attempt"
                    );
                }
            }
        }
        self.stop_what_waits(&file).await;
        let lease = {
            let mut active = self.active.lock().await;
            active.tokens.remove(&file.id);
            active.reasons.remove(&file.id);
            active.exempt.remove(&file.id);
            active.pooled.remove(&file.id);
            active.forget_released(&file.id);
            active.host.finished(&file.id);
            active.leases.remove(&file.id)
        };
        drop(lease);
        self.account_links.ended(file.id);
        self.package_traffic_after(&file).await;
        // A category change that had to leave this file behind can carry on now that it is no
        // longer running; the last file of the package sweeps the former directory. Cheap and
        // silent when the package has no outstanding move, which is the normal case.
        if let Err(error) = self.relocate_package(file.package_id).await {
            tracing::warn!(
                package_id = %file.package_id,
                %error,
                "outstanding category move was not completed"
            );
        }
    }

    /// A stop that came while the attempt was ending by itself found nothing left to stop, and the
    /// attempt left the file waiting for its next start: the row gets the state that was asked
    /// for (RD-1690-02). The file is still in the active set, so no pass starts it meanwhile.
    async fn stop_what_waits(&self, file: &rd_core::DownloadFile) {
        if !self.active.lock().await.reasons.contains_key(&file.id) {
            return;
        }
        let stopped = async {
            let current = self.database.get_download(file.id).await?;
            if current.is_some_and(|current| {
                matches!(
                    current.state,
                    DownloadState::Queued | DownloadState::RetryWait
                )
            }) {
                worker::transition_stopped(self, file).await?;
            }
            anyhow::Ok(())
        };
        if let Err(error) = stopped.await {
            tracing::warn!(%error, download_id = %file.id, "a stop at the end of an attempt was not recorded");
        }
    }

    /// The attempt itself: the external runner, or the built-in HTTP worker.
    async fn attempt(
        &self,
        file: &rd_core::DownloadFile,
        cancellation: CancellationToken,
        runner: Option<Arc<dyn ExternalRunner>>,
    ) -> Result<()> {
        // The trace every attempt on this download belongs to (RD-110-03).
        //
        // Derived from the download id rather than inherited from whoever enqueued it: queued
        // work outlives the request that queued it — this runs minutes later, in another
        // task, possibly after a restart — so there is no request context left to inherit.
        // Deriving means the resolver call, the transfer and post-processing all land in one
        // trace for download `42` without a single function growing a parameter, because
        // `rd_diagnostics` copies an open span's `trace_id` onto everything inside it.
        let trace = rd_core::TraceContext::for_job("download", &file.id.to_string());
        let span = tracing::info_span!(
            "download.run",
            trace_id = %trace.trace_id_hex(),
            download_id = %file.id,
            kind = ?file.kind,
        );
        tracing::Instrument::instrument(
            async {
                // A package move on record has not come to this file yet. Should fetching its
                // partial file fail, the attempt goes on without it: a move that never works
                // must not keep the file from loading.
                if let Err(error) = self.fetch_checkpoint(file).await {
                    tracing::warn!(
                        download_id = %file.id,
                        %error,
                        "the partial file was not fetched from the package's former folder"
                    );
                }
                match runner {
                    Some(runner) => self.run_external(runner, file, cancellation).await,
                    None => worker::run(self, file, cancellation).await,
                }
            },
            span,
        )
        .await
    }
}
