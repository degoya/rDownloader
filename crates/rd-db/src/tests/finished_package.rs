//! What keeps a finished package on the list, one case per kind of work, and the removal once
//! nothing does (RD-1730-05).

use std::path::Path;

use rd_core::{
    CollisionPhase, DownloadId, DownloadPriority, DownloadState, Failure, FailureKind, PackageId,
    PackageState, PostprocessKind, PostprocessState, SignedDuration, StorageOperationKind,
    Timestamp,
};

use crate::{
    Database, FinishedPackage, NewCollisionPrompt, NewStorageOperation, PackageHold,
    StorageOperationOutcome,
};

pub(super) const DONE: [DownloadState; 4] = [
    DownloadState::Resolving,
    DownloadState::Downloading,
    DownloadState::Verifying,
    DownloadState::Completed,
];

pub(super) struct Case {
    directory: tempfile::TempDir,
    pub(super) database: Database,
    pub(super) package: PackageId,
    pub(super) file: DownloadId,
    other: DownloadId,
}

impl Case {
    /// A package of two files, the first of them finished and the second walked through `states`.
    pub(super) async fn new(states: &[DownloadState]) -> Self {
        let directory = tempfile::tempdir().expect("tempdir");
        let database = crate::tests::temp_database(directory.path()).await;
        let (package, files) = super::download_batches::package(
            &database,
            directory.path(),
            "release",
            DownloadPriority::Normal,
            2,
        )
        .await;
        let case = Self {
            directory,
            database,
            package,
            file: files[0],
            other: files[1],
        };
        case.walk(case.file, &DONE).await;
        case.walk(case.other, states).await;
        case.complete().await;
        case
    }

    async fn walk(&self, id: DownloadId, states: &[DownloadState]) {
        for state in states {
            self.database
                .transition_download(id, *state)
                .await
                .expect("transition");
        }
    }

    /// What the pipeline writes when it is through.
    pub(super) async fn complete(&self) {
        self.database
            .set_package_state(self.package, PackageState::Completed, None, None, None)
            .await
            .expect("complete the package");
    }

    async fn finished(&self) -> FinishedPackage {
        let row = self
            .database
            .get_package(self.package)
            .await
            .expect("package")
            .expect("package row");
        FinishedPackage {
            id: self.package,
            completed_at: row.completed_at.expect("the time it finished"),
            keep_failed: true,
        }
    }

    async fn hold(&self) -> Option<PackageHold> {
        let finished = self.finished().await;
        self.database
            .finished_package_hold(finished)
            .await
            .expect("answer")
    }

    /// The removal is refused for `reason`, and everything is still there.
    async fn stays(&self, package: FinishedPackage, reason: PackageHold) {
        let answer = self
            .database
            .remove_finished_package(package)
            .await
            .expect("answer");
        assert_eq!(answer, Some(reason));
        assert!(self.listed().await, "{reason}: the package is still there");
        let files = self
            .database
            .downloads_for_package(self.package)
            .await
            .expect("files");
        assert_eq!(files.len(), 2, "{reason}: with both files");
    }

    pub(super) async fn stays_for(&self, reason: PackageHold) {
        self.stays(self.finished().await, reason).await;
    }

    pub(super) async fn goes(&self) {
        let finished = self.finished().await;
        assert_eq!(
            self.database
                .remove_finished_package(finished)
                .await
                .expect("answer"),
            None
        );
        assert!(!self.listed().await, "the package is gone");
        assert!(
            self.database
                .get_download(self.file)
                .await
                .expect("lookup")
                .is_none(),
            "with its files"
        );
    }

    async fn listed(&self) -> bool {
        self.database
            .get_package(self.package)
            .await
            .expect("lookup")
            .is_some()
    }

    pub(super) async fn step(&self, kind: PostprocessKind, state: PostprocessState) {
        self.database
            .checkpoint_postprocess(
                self.package.to_string(),
                kind,
                "release".to_owned(),
                state,
                None,
                None,
            )
            .await
            .expect("step");
    }
}

fn transient() -> Failure {
    Failure::new(
        FailureKind::Transient {
            retry_after_seconds: None,
        },
        "server busy",
    )
}

#[tokio::test]
async fn a_package_with_nothing_left_to_do_goes_with_its_rows() {
    let case = Case::new(&DONE).await;
    let mut events = case.database.subscribe();
    assert_eq!(case.hold().await, None);
    assert!(case.listed().await, "asking removes nothing");

    case.goes().await;

    let event = events.recv().await.expect("the removal is announced");
    assert_eq!(event.payload["removed"], true);
    assert_eq!(
        event.payload["removed_package_ids"],
        serde_json::json!([case.package])
    );
    let mut removed = case.database.take_finished_removals();
    removed.sort_by_key(ToString::to_string);
    let mut both = vec![case.file, case.other];
    both.sort_by_key(ToString::to_string);
    assert_eq!(removed, both);
    assert!(case.database.take_finished_removals().is_empty());
}

/// Every step of the pipeline, waiting and running: repair, unpack, scan, script, upload, sort.
#[tokio::test]
async fn a_seeding_file_keeps_it_until_it_stopped() {
    let case = Case::new(&[
        DownloadState::Resolving,
        DownloadState::Downloading,
        DownloadState::Seeding,
    ])
    .await;
    case.stays_for(PackageHold::Files).await;

    case.walk(case.other, &[DownloadState::Completed]).await;
    case.complete().await;
    case.goes().await;
}

#[tokio::test]
async fn a_file_that_waits_is_paused_or_runs_keeps_it() {
    let walks: [&[DownloadState]; 4] = [
        &[],
        &[DownloadState::Paused],
        &[DownloadState::Resolving, DownloadState::Downloading],
        &[
            DownloadState::Resolving,
            DownloadState::Downloading,
            DownloadState::RetryWait,
        ],
    ];
    for states in walks {
        let case = Case::new(states).await;
        let mut package = case.finished().await;
        case.stays(package, PackageHold::Files).await;
        package.keep_failed = false;
        case.stays(package, PackageHold::Files).await;
    }
}

#[tokio::test]
async fn a_failed_file_follows_the_setting() {
    let case = Case::new(&[DownloadState::Resolving]).await;
    case.database
        .record_failure(case.other, transient(), None)
        .await
        .expect("failure");
    case.complete().await;
    let mut package = case.finished().await;
    case.stays(package, PackageHold::Failed).await;

    package.keep_failed = false;
    assert_eq!(
        case.database
            .remove_finished_package(package)
            .await
            .expect("answer"),
        None
    );
    assert!(!case.listed().await);
}

#[tokio::test]
async fn a_retry_that_is_due_later_keeps_it_whatever_the_setting() {
    let case = Case::new(&[DownloadState::Resolving]).await;
    case.database
        .record_failure(case.other, transient(), None)
        .await
        .expect("failure");
    assert!(
        case.database
            .schedule_auto_retry(
                case.other,
                Some(Timestamp::now() + SignedDuration::from_hours(1)),
            )
            .await
            .expect("schedule")
    );
    case.complete().await;
    let mut package = case.finished().await;
    package.keep_failed = false;
    case.stays(package, PackageHold::Retry).await;
}

#[tokio::test]
async fn a_question_about_a_name_keeps_it_whatever_the_setting() {
    let case = Case::new(&[
        DownloadState::Resolving,
        DownloadState::Downloading,
        DownloadState::Verifying,
        DownloadState::Blocked,
    ])
    .await;
    case.database
        .open_collision_prompt(NewCollisionPrompt {
            download_id: case.other,
            target_name: "1.bin".to_owned(),
            phase: CollisionPhase::AfterTransfer,
            existing_bytes: None,
        })
        .await
        .expect("prompt");
    case.complete().await;
    let mut package = case.finished().await;
    package.keep_failed = false;
    case.stays(package, PackageHold::Question).await;
}

#[tokio::test]
async fn a_package_that_is_not_finished_or_finished_again_stays() {
    let case = Case::new(&DONE).await;
    let mut package = case.finished().await;
    package.completed_at += SignedDuration::from_secs(-1);
    case.stays(package, PackageHold::NotFinished).await;

    let package = case.finished().await;
    case.database
        .set_package_state(case.package, PackageState::Postprocessing, None, None, None)
        .await
        .expect("again");
    case.stays(package, PackageHold::NotFinished).await;
}

/// The answers are read from the file, so a restart in the gap between two steps changes none.
#[tokio::test]
async fn what_keeps_it_is_still_known_after_a_restart() {
    let case = Case::new(&DONE).await;
    case.database
        .enqueue_postprocess_steps(
            case.package.to_string(),
            vec![(PostprocessKind::Upload, "release".to_owned(), 0)],
        )
        .await
        .expect("queue the step");
    case.complete().await;
    let finished = case.finished().await;
    case.database.close().await.expect("close");

    let database = reopen(case.directory.path()).await;
    assert_eq!(
        database
            .remove_finished_package(finished)
            .await
            .expect("answer"),
        Some(PackageHold::Postprocess)
    );
}

async fn reopen(directory: &Path) -> Database {
    crate::tests::temp_database(directory).await
}

#[tokio::test]
async fn the_end_of_the_work_is_signalled() {
    let case = Case::new(&DONE).await;
    let operation = case
        .database
        .start_storage_operation(NewStorageOperation {
            kind: StorageOperationKind::Dedupe,
            package_id: Some(case.package),
            download_id: None,
            source_path: "/from/0.bin".to_owned(),
            target_path: "/to/0.bin".to_owned(),
            size_bytes: None,
        })
        .await
        .expect("operation");
    let mut work = case.database.watch_package_work();
    work.borrow_and_update();

    case.database
        .finish_storage_operation(operation, StorageOperationOutcome::completed(None, None))
        .await
        .expect("finished");
    assert!(work.has_changed().expect("open"), "a move that ended");

    work.borrow_and_update();
    case.complete().await;
    assert!(work.has_changed().expect("open"), "a completed package");
}
