//! A provider whose own queue has no room for one more job (RD-1680-01).
//!
//! The bundled TorBox plugin says so with a transient refusal under [`QUEUE_FULL`]; no other
//! refusal starts a wait, and the plugin contract knows nothing of it. It means that nothing was
//! created, which is what sets it apart from a lost answer: the two attempts a row has are for submits nobody knows the end of, and this
//! one's end is known. So the row goes back to where it stood after its first attempt. After
//! the pause the provider is asked what it holds, and only then is the source handed over
//! again; the person may have added the same content there in the meantime.
//!
//! The refusal's code on the row is what marks the wait. It leaves the row in the same write
//! that counts the next attempt, so a stop inside that call is a lost answer like any other.
//! Two things do not end a wait: a look at the account that fails for now, and a hand-over
//! refused under [`RATE_LIMITED`], which created nothing either.

use super::*;

/// The code of `plugins/torbox-jobs` for a create call refused because TorBox's queue is full.
const QUEUE_FULL: &str = "torbox_jobs.queue_full";

/// Its code for TorBox's "too many requests" (HTTP 429).
const RATE_LIMITED: &str = "torbox_jobs.rate_limited";

/// The pause when the plugin names none.
const PAUSE: u64 = rd_core::MAX_POLL_SECONDS;

/// The longest pause a provider can ask for. More than a poll may wait, because a submit that
/// is refused counts against the account's request budget.
const LONGEST_PAUSE: u64 = 3_600;

/// How long after it was added a job may still wait. The row's age and not the wait's: that is
/// what is written down, so no restart starts it over.
const GIVE_UP_AFTER: rd_core::SignedDuration = rd_core::SignedDuration::from_secs(86_400);

/// The end of such a wait.
const QUEUE_STAYED_FULL: &str = "remote_job.queue_stayed_full";

pub(super) fn is_queue_full(code: &str) -> bool {
    code == QUEUE_FULL
}

/// Whether the last thing this row heard is that there is no room.
pub(super) fn waits_for_room(job: &RemoteJob) -> bool {
    job.state == RemoteJobState::Submitting && job.code.as_deref().is_some_and(is_queue_full)
}

/// The write before a hand-over that follows such a wait: the first attempt again.
pub(super) fn after_a_wait() -> AdvanceRemoteJob {
    AdvanceRemoteJob {
        restart_submit: true,
        code: Some(None),
        message: Some(None),
        ..AdvanceRemoteJob::default()
    }
}

/// Whether a hand-over during a wait was refused for the number of requests alone.
pub(super) fn is_out_of_requests(job: &RemoteJob, refusal: &JobRefusal) -> bool {
    waits_for_room(job) && refusal.retryable && refusal.code == RATE_LIMITED
}

/// Whether a look during a wait failed in a way that passes.
pub(super) fn is_failed_look(job: &RemoteJob, refusal: &JobRefusal) -> bool {
    waits_for_room(job) && refusal.retryable && !is_queue_full(&refusal.code)
}

impl RemoteJobService {
    /// Goes on with a wait under the reason it already has. `job` is the row as it was read
    /// before the call, so it still carries that reason.
    pub(super) async fn wait_on(
        &self,
        job: &RemoteJob,
        pause: Option<u64>,
        now: Timestamp,
    ) -> anyhow::Result<()> {
        let refusal = JobRefusal {
            code: QUEUE_FULL.to_owned(),
            message: job.message.clone().unwrap_or_default(),
            retryable: true,
            retry_after_seconds: pause,
        };
        self.wait_for_room(job, refusal, now).await
    }

    /// [`Self::wait_on`] after too many requests. TorBox counts create calls by the hour, so
    /// the pause is never shorter than the usual one.
    pub(super) async fn wait_out_requests(
        &self,
        job: &RemoteJob,
        refusal: &JobRefusal,
        now: Timestamp,
    ) -> anyhow::Result<()> {
        let pause = refusal.retry_after_seconds.unwrap_or(PAUSE).max(PAUSE);
        self.wait_on(job, Some(pause), now).await
    }

    /// Keeps the row for another try, or ends it once it is too old for one.
    pub(super) async fn wait_for_room(
        &self,
        job: &RemoteJob,
        refusal: JobRefusal,
        now: Timestamp,
    ) -> anyhow::Result<()> {
        if now >= job.created_at + GIVE_UP_AFTER {
            return self
                .fail(
                    job,
                    QUEUE_STAYED_FULL,
                    "a day after the job was added the provider's own queue is still full",
                )
                .await;
        }
        let pause = refusal
            .retry_after_seconds
            .unwrap_or(PAUSE)
            .clamp(rd_core::MIN_POLL_SECONDS, LONGEST_PAUSE);
        let pause = rd_core::SignedDuration::from_secs(i64::try_from(pause).unwrap_or(MAX_POLL));
        self.inner
            .database
            .advance_remote_job(
                job.id,
                AdvanceRemoteJob {
                    restart_submit: true,
                    code: Some(Some(refusal.code)),
                    message: Some(Some(clip(&refusal.message))),
                    next_poll_at: Some(Some(now + pause)),
                    ..AdvanceRemoteJob::default()
                },
            )
            .await?;
        Ok(())
    }
}
