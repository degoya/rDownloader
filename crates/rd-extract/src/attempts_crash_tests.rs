//! Crash and restart around the count of a package's post-processing runs (RD-1620-06, recovery
//! matrix).
//!
//! The crash point returns an error out of the counted run with neither the pipeline nor the end
//! of the count behind it, which leaves what a process that ends during a run leaves: the count
//! raised, the package `Postprocessing`. The restart is a new service whose `recover` finds it.

use rd_core::{PackageState, PostprocessState};
use rd_db::Database;

use crate::{
    ExtractionTrigger,
    attempts::{INTERRUPTED_REPEATEDLY, MAX_UNFINISHED_ATTEMPTS},
    attempts_tests::{Fixture, restart},
    tests::extraction_inner,
};

/// Begins a run and stops it at the crash point.
async fn stopped_run(database: &Database, temp: &std::path::Path, fixture: &Fixture) {
    let guard = rd_core::failpoint::FailpointGuard::once("postprocess.after_attempt_recorded");
    let inner = extraction_inner(database, temp);
    let result = crate::attempts::run(&inner, fixture.package_id, ExtractionTrigger::Auto).await;
    assert!(result.is_err(), "the run went past its crash point");
    assert!(guard.fired(), "the crash point was never reached");
}

#[tokio::test]
async fn a_run_stopped_once_is_finished_by_the_next_start_and_the_count_ends() {
    let temp = tempfile::tempdir().expect("tempdir");
    let fixture = Fixture::interrupted(temp.path()).await;
    stopped_run(&fixture.database, temp.path(), &fixture).await;

    restart(&fixture.database, temp.path(), fixture.package_id).await;

    assert_eq!(fixture.state().await, PackageState::Completed);
    assert!(fixture.payload().exists(), "the archive was unpacked");
    assert_eq!(fixture.attempts().await, 0, "a run that ended clears them");
}

#[tokio::test]
async fn a_package_stopped_every_time_is_given_up_by_the_start_after_the_last_attempt() {
    let temp = tempfile::tempdir().expect("tempdir");
    let fixture = Fixture::interrupted(temp.path()).await;
    for _ in 0..MAX_UNFINISHED_ATTEMPTS {
        stopped_run(&fixture.database, temp.path(), &fixture).await;
        assert_eq!(fixture.state().await, PackageState::Postprocessing);
    }

    restart(&fixture.database, temp.path(), fixture.package_id).await;

    assert_eq!(fixture.state().await, PackageState::Failed);
    assert!(!fixture.payload().exists(), "the pipeline was started");
    let step = fixture.unpack_step().await;
    assert_eq!(step.state, PostprocessState::Failed, "{step:?}");
    assert_eq!(step.code.as_deref(), Some(INTERRUPTED_REPEATEDLY));
}
