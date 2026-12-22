//! How often a package's post-processing may end with the process before it is no longer started
//! by itself (RD-1620-06).
//!
//! `recover()` takes up every package a stop left in post-processing. When the pipeline itself
//! is what ends the process, that is a circle: every start begins the same run again. So a run
//! is counted on the package before it begins, and taken off when it ends, whatever it ended
//! with. What is left on the count are runs the process did not survive; past
//! [`MAX_UNFINISHED_ATTEMPTS`] in a row the package is marked failed instead, and a run a person
//! asks for starts the count over.
//!
//! A stop that was asked for — a restart, an update, a signal — says nothing about the package,
//! however long its unpack was going to take. The run in progress is taken off the count the
//! moment the stop is requested, not at the end of it: by then a supervisor's patience may be
//! over. What still counts is an end nobody announced, a power cut among them, which is why it
//! takes several in a row on the same package.

use anyhow::Result;
use rd_core::{PackageId, PackageState, PostprocessState, PostprocessStep};
use rd_db::Database;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::{
    ExtractionService, ExtractionTrigger, Inner, package_job,
    steps::{Outcome, checkpoint_coded},
};

/// How many runs in a row may end with the process. One is an accident, two may be; the third
/// one on the same package is the package.
pub(crate) const MAX_UNFINISHED_ATTEMPTS: u32 = 3;

/// The step a package was given up at, with the number of `attempts`.
pub(crate) const INTERRUPTED_REPEATEDLY: &str = "postprocess.interrupted_repeatedly";
/// A step after it, which was never reached.
pub(crate) const INTERRUPTED_NOT_RUN: &str = "postprocess.interrupted_not_run";

/// The counted run in progress, and whether a stop was asked for.
///
/// The lock is held across the write of the count, so a stop and a beginning run meet in one
/// order or the other: a run is either taken off again or never counted.
#[derive(Default)]
pub(crate) struct Attempts(Mutex<State>);

#[derive(Default)]
struct State {
    counted: Option<PackageId>,
    stopping: bool,
}

impl Attempts {
    /// Counts a run that is about to begin; answers how many have begun without an end, this
    /// one included. Nothing is counted any more once a stop was asked for.
    async fn begin(&self, database: &Database, id: PackageId, fresh: bool) -> Result<u32> {
        let mut state = self.0.lock().await;
        if state.stopping {
            return Ok(0);
        }
        let attempts = database.begin_postprocess_attempt(id, fresh).await?;
        state.counted = Some(id);
        Ok(attempts)
    }

    /// The run came to an end of its own.
    async fn end(&self, database: &Database, id: PackageId) {
        let mut state = self.0.lock().await;
        state.counted = None;
        if let Err(error) = database.clear_postprocess_attempts(id).await {
            tracing::warn!(package_id = %id, %error, "the post-processing attempts were not cleared");
        }
    }

    /// A stop was asked for: the run in progress no longer counts, and none after it does.
    pub(crate) async fn stop(&self, database: &Database) {
        let mut state = self.0.lock().await;
        state.stopping = true;
        if let Some(id) = state.counted.take()
            && let Err(error) = database.withdraw_postprocess_attempt(id).await
        {
            tracing::warn!(package_id = %id, %error, "the post-processing attempt was not withdrawn");
        }
    }
}

impl ExtractionService {
    /// Takes the run in progress off its package's count as soon as `stop` is cancelled, which
    /// is well before [`Self::shutdown`]: the HTTP surface drains first.
    pub fn withdraw_attempt_on(&self, stop: CancellationToken) {
        let service = self.clone();
        tokio::spawn(async move {
            stop.cancelled().await;
            service.inner.attempts.stop(&service.inner.database).await;
        });
    }
}

/// Runs a package's pipeline as a counted attempt, or gives the package up when too many before
/// it did not come to an end.
pub(crate) async fn run(
    inner: &Inner,
    package_id: PackageId,
    trigger: ExtractionTrigger,
) -> Result<()> {
    let attempts = inner
        .attempts
        .begin(&inner.database, package_id, trigger.is_manual())
        .await?;
    if attempts > MAX_UNFINISHED_ATTEMPTS {
        let given_up = give_up(inner, package_id, attempts - 1).await;
        inner.attempts.end(&inner.database, package_id).await;
        return given_up;
    }
    rd_core::failpoint!("postprocess.after_attempt_recorded", || {
        anyhow::anyhow!("crash point: the attempt is counted and the pipeline has not begun")
    });
    let result = package_job::run_package(inner, package_id, trigger).await;
    inner.attempts.end(&inner.database, package_id).await;
    result
}

/// Marks the package failed at the step its last run was in, and says why on that step.
async fn give_up(inner: &Inner, package_id: PackageId, attempts: u32) -> Result<()> {
    tracing::warn!(
        %package_id,
        attempts,
        "post-processing ended with the service every time; it is no longer started by itself"
    );
    let owner = package_id.to_string();
    let steps = inner.database.list_postprocess_steps(&owner).await?;
    let unfinished: Vec<&PostprocessStep> = steps
        .iter()
        .filter(|step| {
            matches!(
                step.state,
                PostprocessState::Queued | PostprocessState::Running
            )
        })
        .collect();
    let reached = unfinished
        .iter()
        .position(|step| step.state == PostprocessState::Running)
        .unwrap_or_default();
    // The step that names the reason last: a stop in between leaves it for the next start.
    for (_, step) in unfinished
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != reached)
    {
        checkpoint_coded(
            inner,
            &owner,
            step.kind,
            &step.source_path,
            PostprocessState::Skipped,
            None,
            Outcome::new(
                INTERRUPTED_NOT_RUN,
                &[],
                "not run: post-processing was halted after several interruptions",
            ),
        )
        .await?;
    }
    if let Some(step) = unfinished.get(reached) {
        checkpoint_coded(
            inner,
            &owner,
            step.kind,
            &step.source_path,
            PostprocessState::Failed,
            None,
            Outcome::new(
                INTERRUPTED_REPEATEDLY,
                &[("attempts", attempts.to_string())],
                format!("post-processing was started {attempts} times and ended with the service each time"),
            ),
        )
        .await?;
    }
    inner
        .database
        .set_package_state(package_id, PackageState::Failed, None, None, None)
        .await
}
