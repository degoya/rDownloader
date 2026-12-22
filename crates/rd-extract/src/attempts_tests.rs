//! RD-1620-06: which ends of a post-processing run count towards giving a package up, and what
//! starts the count over.

use std::{path::PathBuf, sync::Arc, time::Duration};

use anyhow::Result;
use async_trait::async_trait;
use rd_core::{PackageId, PackageState, PostprocessKind, PostprocessState};
use rd_db::Database;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::{
    ExtractionConfig, ExtractionService, ExtractionTrigger, PluginStepJob, PluginStepOutcome,
    PluginStepRunner,
    attempts::{INTERRUPTED_NOT_RUN, INTERRUPTED_REPEATEDLY, MAX_UNFINISHED_ATTEMPTS},
    tests::{seed_nested_package, wait_until_finished},
};

fn config(temp: &std::path::Path) -> ExtractionConfig {
    ExtractionConfig {
        default_passwords_file: temp.join("passwords.txt"),
        rar_timeout: Duration::from_secs(5),
        default_scripts_directory: temp.join("scripts"),
        hold: rd_core::PostprocessHold::new(),
        quiet_hold: rd_core::PostprocessHold::new(),
        upload_limit: None,
    }
}

/// A package whose archive unpacks, left the way an ended process leaves one: post-processing,
/// its unpack step running and a cleanup queued behind it.
pub(crate) struct Fixture {
    pub(crate) database: Database,
    pub(crate) package_id: PackageId,
    destination: PathBuf,
}

impl Fixture {
    pub(crate) async fn interrupted(temp: &std::path::Path) -> Self {
        let database = Database::open(temp.join("extract.sqlite"))
            .await
            .expect("database");
        let destination = temp.join("dl");
        let package_id = seed_nested_package(&database, &destination, 1).await;
        let fixture = Self {
            database,
            package_id,
            destination,
        };
        for (kind, source, state) in [
            (
                PostprocessKind::ExtractZip,
                fixture.archive(),
                PostprocessState::Running,
            ),
            (
                PostprocessKind::Cleanup,
                "cleanup".to_owned(),
                PostprocessState::Queued,
            ),
        ] {
            fixture
                .database
                .checkpoint_postprocess(package_id.to_string(), kind, source, state, None, None)
                .await
                .expect("step");
        }
        fixture
            .database
            .set_package_state(package_id, PackageState::Postprocessing, None, None, None)
            .await
            .expect("state");
        fixture
    }

    fn archive(&self) -> String {
        self.destination
            .join("level1.zip")
            .to_string_lossy()
            .into_owned()
    }

    /// Records `count` runs that ended with the process.
    async fn unfinished_attempts(&self, count: u32) {
        for _ in 0..count {
            self.database
                .begin_postprocess_attempt(self.package_id, false)
                .await
                .expect("attempt");
        }
    }

    pub(crate) fn payload(&self) -> PathBuf {
        self.destination.join("payload.txt")
    }

    pub(crate) async fn state(&self) -> PackageState {
        self.database
            .get_package(self.package_id)
            .await
            .expect("package")
            .expect("package row")
            .state
    }

    /// The runs on the count. Read by counting one in and taking it out again, since nothing
    /// but the pipeline needs the number.
    pub(crate) async fn attempts(&self) -> u32 {
        self.unfinished_attempts(1).await;
        self.database
            .withdraw_postprocess_attempt(self.package_id)
            .await
            .expect("count")
    }

    pub(crate) async fn unpack_step(&self) -> rd_core::PostprocessStep {
        self.step(PostprocessKind::ExtractZip).await
    }

    async fn step(&self, kind: PostprocessKind) -> rd_core::PostprocessStep {
        self.database
            .list_postprocess_steps(&self.package_id.to_string())
            .await
            .expect("steps")
            .into_iter()
            .find(|step| step.kind == kind)
            .expect("step")
    }
}

/// A start of the service that takes up what the last one left, until the package is through.
pub(crate) async fn restart(database: &Database, temp: &std::path::Path, package_id: PackageId) {
    let service = ExtractionService::start(database.clone(), config(temp));
    service.recover().await.expect("recover");
    wait_until_finished(&service, package_id).await;
    service.shutdown().await;
}

#[tokio::test]
async fn a_package_whose_runs_never_ended_is_marked_failed_and_not_started_again() {
    let temp = tempfile::tempdir().expect("tempdir");
    let fixture = Fixture::interrupted(temp.path()).await;
    fixture.unfinished_attempts(MAX_UNFINISHED_ATTEMPTS).await;

    restart(&fixture.database, temp.path(), fixture.package_id).await;

    assert_eq!(fixture.state().await, PackageState::Failed);
    assert!(!fixture.payload().exists(), "the pipeline was started");
    let step = fixture.unpack_step().await;
    assert_eq!(step.state, PostprocessState::Failed, "{step:?}");
    assert_eq!(step.code.as_deref(), Some(INTERRUPTED_REPEATEDLY));
    assert_eq!(
        step.params.get("attempts").cloned(),
        Some(MAX_UNFINISHED_ATTEMPTS.to_string())
    );
    let after = fixture.step(PostprocessKind::Cleanup).await;
    assert_eq!(after.state, PostprocessState::Skipped, "{after:?}");
    assert_eq!(after.code.as_deref(), Some(INTERRUPTED_NOT_RUN));

    // Nothing is left for the next start to take up.
    restart(&fixture.database, temp.path(), fixture.package_id).await;
    assert_eq!(fixture.state().await, PackageState::Failed);
    assert!(!fixture.payload().exists());
}

#[tokio::test]
async fn one_attempt_below_the_limit_is_still_run_and_its_end_clears_the_count() {
    let temp = tempfile::tempdir().expect("tempdir");
    let fixture = Fixture::interrupted(temp.path()).await;
    fixture
        .unfinished_attempts(MAX_UNFINISHED_ATTEMPTS - 1)
        .await;

    restart(&fixture.database, temp.path(), fixture.package_id).await;

    assert_eq!(fixture.state().await, PackageState::Completed);
    assert!(fixture.payload().exists());
    assert_eq!(fixture.attempts().await, 0);
}

#[tokio::test]
async fn a_run_somebody_asks_for_starts_the_count_over() {
    let temp = tempfile::tempdir().expect("tempdir");
    let fixture = Fixture::interrupted(temp.path()).await;
    fixture.unfinished_attempts(MAX_UNFINISHED_ATTEMPTS).await;
    restart(&fixture.database, temp.path(), fixture.package_id).await;
    assert_eq!(fixture.state().await, PackageState::Failed);
    // As if a start had been stopped before it cleared the count.
    fixture
        .unfinished_attempts(MAX_UNFINISHED_ATTEMPTS + 1)
        .await;

    let service = ExtractionService::start(fixture.database.clone(), config(temp.path()));
    service
        .request(fixture.package_id, ExtractionTrigger::Manual)
        .await
        .expect("request");
    wait_until_finished(&service, fixture.package_id).await;
    service.shutdown().await;

    assert_eq!(fixture.state().await, PackageState::Completed);
    assert!(fixture.payload().exists());
    assert_eq!(fixture.attempts().await, 0);
}

const STEP: &str = "019d0000-0000-7000-8000-00000000a77e";

/// A step that takes longer than any stop waits: it says it began and never ends.
struct Endless {
    began: Notify,
}

#[async_trait]
impl PluginStepRunner for Endless {
    fn installed(&self, plugin_id: &str) -> bool {
        plugin_id == STEP
    }

    async fn run(&self, _plugin_id: &str, _job: PluginStepJob<'_>) -> Result<PluginStepOutcome> {
        self.began.notify_one();
        std::future::pending().await
    }
}

/// A restart or an update during a long run, more often than the limit: the process is gone
/// while the run is still going, and the package is none the worse for it.
#[tokio::test]
async fn a_stop_that_was_asked_for_during_a_run_never_counts() {
    let temp = tempfile::tempdir().expect("tempdir");
    let fixture = Fixture::interrupted(temp.path()).await;
    fixture
        .database
        .set_setting(
            "service.settings".to_owned(),
            serde_json::json!({ "plugin_steps": [STEP] }),
        )
        .await
        .expect("settings");
    for round in 0..=MAX_UNFINISHED_ATTEMPTS {
        let endless = Arc::new(Endless {
            began: Notify::new(),
        });
        let service = ExtractionService::start_with_plugins(
            fixture.database.clone(),
            config(temp.path()),
            Some(Arc::clone(&endless) as Arc<dyn PluginStepRunner>),
            None,
            None,
        );
        let stop = CancellationToken::new();
        service.withdraw_attempt_on(stop.clone());
        service.recover().await.expect("recover");
        tokio::time::timeout(Duration::from_secs(10), endless.began.notified())
            .await
            .expect("the run got to its long step");
        assert_eq!(fixture.state().await, PackageState::Postprocessing);
        // Every second round only the request for the stop gets through before the process ends.
        if round % 2 == 0 {
            stop.cancel();
        } else {
            service.shutdown().await;
        }
        tokio::time::timeout(Duration::from_secs(10), async {
            while fixture.attempts().await != 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the run in progress is off the count");
    }

    restart(&fixture.database, temp.path(), fixture.package_id).await;
    assert_eq!(fixture.state().await, PackageState::Completed);
}
