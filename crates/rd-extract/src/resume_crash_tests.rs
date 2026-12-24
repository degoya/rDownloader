//! What the next start does with a package that was stopped around the deletion of its archives
//! (RD-1650-31, recovery matrix): the deletion is finished, once, and inner archives are unpacked.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use rd_core::{
    EventKind, ExtractionResult, PackageId, PackageState, PostprocessKind, PostprocessState,
    PostprocessStep,
};
use rd_db::Database;
use serde_json::json;

use crate::{
    ExtractionTrigger,
    crash_tests::{package_state, restart},
    sync_job_tests::{Recorder, inner_with, repaired_package},
    tests::{extraction_inner, nested_zip},
    unpack_same_names_tests::{names_in, zip_of},
    unpack_subfolder_tests::{database_with, seed_archives},
};

const BEFORE: &str = "postprocess.before_archives_deleted";
const AFTER: &str = "postprocess.after_archives_deleted";

struct Stopped {
    temp: tempfile::TempDir,
    database: Database,
    folder: PathBuf,
    package: PackageId,
}

impl Stopped {
    /// A package of `archives` stopped at the crash point `at`, reached for the `skip` + 1st time,
    /// with its steps as the next start finds them.
    async fn at(
        at: &'static str,
        skip: u32,
        settings: serde_json::Value,
        archives: &[(&str, Vec<u8>)],
    ) -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = database_with(temp.path(), settings).await;
        let folder = temp.path().join("dl");
        let package = seed_archives(&database, &folder, None, archives).await;
        // Neither is this package's: a person put one there, another package brought the other.
        std::fs::write(folder.join("mine.zip"), zip_of(&[("mine.txt", b"mine")])).expect("mine");
        let theirs = ("theirs.zip", zip_of(&[("theirs.txt", b"theirs")]));
        seed_archives(&database, &folder, None, &[theirs]).await;

        let stopped = Self {
            temp,
            database,
            folder,
            package,
        };
        let guard = rd_core::failpoint::FailpointGuard::after(at, skip);
        let inner = inner_with(&stopped.database, stopped.temp.path(), stopped.disk());
        let result =
            crate::package_job::run_package(&inner, package, ExtractionTrigger::Auto).await;
        assert!(result.is_err(), "the pipeline ran past its crash point");
        assert!(guard.fired(), "the crash point was never reached");
        let recovered = stopped.database.recover_interrupted().await;
        recovered.expect("what every start does first");
        stopped
    }

    /// `a.zip` unpacked and recorded, and still there although it is to be deleted.
    async fn before_the_deletion() -> Self {
        let archive = zip_of(&[("film.mkv", b"film"), ("Extras/extra.txt", b"extra")]);
        let settings = json!({ "default_level": "delete" });
        let stopped = Self::at(BEFORE, 0, settings, &[("a.zip", archive)]).await;
        assert!(stopped.folder.join("a.zip").exists());
        let unpacked = stopped.step(PostprocessKind::ExtractZip).await;
        assert_eq!(unpacked.state, PostprocessState::Completed);
        stopped
    }

    fn disk(&self) -> Arc<Recorder> {
        Arc::new(Recorder::of(&self.folder, &["a.zip"]))
    }

    /// The run the next start asks for.
    async fn go_on(&self, disk: Arc<Recorder>) {
        let inner = inner_with(&self.database, self.temp.path(), disk);
        crate::package_job::run_package(&inner, self.package, ExtractionTrigger::Auto)
            .await
            .expect("the pipeline");
        assert_eq!(
            package_state(&self.database, self.package).await,
            PackageState::Completed
        );
    }

    async fn steps(&self) -> Vec<PostprocessStep> {
        let owner = self.package.to_string();
        let steps = self.database.list_postprocess_steps(&owner).await;
        steps.expect("steps")
    }

    async fn step(&self, kind: PostprocessKind) -> PostprocessStep {
        let mut steps = self.steps().await;
        steps.retain(|step| step.kind == kind);
        assert_eq!(steps.len(), 1, "{steps:?}");
        steps.remove(0)
    }

    /// `a.zip` stayed, and the step of its deletion ended with `state` and `code`.
    async fn assert_kept(&self, state: PostprocessState, code: Option<&str>) {
        assert!(self.folder.join("a.zip").exists());
        let step = self.step(PostprocessKind::DeleteArchives).await;
        assert_eq!((step.state, step.code.as_deref()), (state, code));
    }

    async fn result(&self) -> Option<ExtractionResult> {
        let package = self.database.get_package(self.package).await;
        package
            .expect("package")
            .expect("the package")
            .extraction_result
    }
}

#[tokio::test]
async fn archives_still_to_be_deleted_go_at_the_next_start_once_their_files_are_synced() {
    let stopped = Stopped::before_the_deletion().await;
    let disk = stopped.disk();

    stopped.go_on(Arc::clone(&disk)).await;

    assert_eq!(
        names_in(&stopped.folder),
        ["Extras", "film.mkv", "mine.zip", "theirs.zip"]
    );
    assert_eq!(
        disk.before(&stopped.folder, "a.zip").0,
        ["Extras/extra.txt", "film.mkv"]
    );
    let step = stopped.step(PostprocessKind::DeleteArchives).await;
    assert_eq!(step.state, PostprocessState::Completed);
    assert_eq!(step.code.as_deref(), Some("postprocess.archives_removed"));
    assert_eq!(stopped.result().await, Some(ExtractionResult::Success));
}

#[tokio::test]
async fn an_archive_whose_files_cannot_be_synced_at_the_next_start_stays() {
    let stopped = Stopped::before_the_deletion().await;
    let disk = Recorder::of(&stopped.folder, &["a.zip"]).refusing("film.mkv");

    stopped.go_on(Arc::new(disk)).await;

    let code = Some("postprocess.sync_failed");
    stopped.assert_kept(PostprocessState::Failed, code).await;
}

#[tokio::test]
async fn an_archive_stays_when_a_file_that_came_out_of_it_is_gone_by_the_next_start() {
    let stopped = Stopped::before_the_deletion().await;
    std::fs::remove_file(stopped.folder.join("film.mkv")).expect("remove");

    stopped.go_on(stopped.disk()).await;

    let code = Some("postprocess.sync_failed");
    stopped.assert_kept(PostprocessState::Failed, code).await;
}

#[tokio::test]
async fn another_file_under_the_name_of_the_archive_stays_at_the_next_start() {
    let stopped = Stopped::before_the_deletion().await;
    std::fs::write(stopped.folder.join("a.zip"), b"somebody else's").expect("another file");

    stopped.go_on(stopped.disk()).await;

    let code = Some("postprocess.delete_failed");
    stopped.assert_kept(PostprocessState::Failed, code).await;
}

#[tokio::test]
async fn an_archive_stays_when_it_is_not_to_be_deleted_any_more_at_the_next_start() {
    let stopped = Stopped::before_the_deletion().await;
    let settings = json!({ "default_level": "unpack" });
    let set = stopped
        .database
        .set_setting("service.settings".to_owned(), settings);
    set.await.expect("settings");

    stopped.go_on(stopped.disk()).await;

    stopped.assert_kept(PostprocessState::Skipped, None).await;
}

/// The archive's sync had failed before the stop; the system answers the next one with success.
#[tokio::test]
async fn an_archive_kept_by_a_failed_sync_stays_after_a_stop() {
    let stopped = Stopped::before_the_deletion().await;
    crate::steps::checkpoint_coded(
        &extraction_inner(&stopped.database, stopped.temp.path()),
        &stopped.package.to_string(),
        PostprocessKind::DeleteArchives,
        &stopped.folder.join("a.zip").to_string_lossy(),
        PostprocessState::Failed,
        None,
        crate::sync_job::kept("film.mkv: the drive is broken"),
    )
    .await
    .expect("the step");

    stopped.go_on(stopped.disk()).await;

    let code = Some("postprocess.sync_failed");
    stopped.assert_kept(PostprocessState::Failed, code).await;
}

/// A version before RD-1650-31 recorded neither what is to be deleted nor that a start may go on.
#[tokio::test]
async fn a_package_stopped_without_the_records_is_left_as_it_was() {
    let stopped = Stopped::before_the_deletion().await;
    for (kind, state, record) in [
        (
            PostprocessKind::ExtractZip,
            PostprocessState::Completed,
            Some(br#"{"files": ["film.mkv"], "replaced": [], "renamed": []}"#.to_vec()),
        ),
        (
            PostprocessKind::DeleteArchives,
            PostprocessState::Queued,
            None,
        ),
    ] {
        let source = stopped.step(kind).await.source_path;
        let owner = stopped.package.to_string();
        stopped
            .database
            .checkpoint_postprocess_with(owner, kind, source, state, None, None, record)
            .await
            .expect("the step");
    }

    stopped.go_on(stopped.disk()).await;

    let code = Some("postprocess.not_run");
    stopped.assert_kept(PostprocessState::Skipped, code).await;
}

#[tokio::test]
async fn a_package_stopped_after_its_archives_went_is_finished_once_and_not_started_again() {
    let archive = zip_of(&[("film.mkv", b"film")]);
    let settings = json!({ "default_level": "delete" });
    let stopped = Stopped::at(AFTER, 0, settings, &[("a.zip", archive)]).await;
    assert!(!stopped.folder.join("a.zip").exists());

    restart(&stopped.database, stopped.temp.path(), stopped.package).await;

    assert_eq!(
        package_state(&stopped.database, stopped.package).await,
        PackageState::Completed
    );
    let step = stopped.step(PostprocessKind::DeleteArchives).await;
    assert_eq!(step.state, PostprocessState::Completed);
    assert_eq!(step.code.as_deref(), Some("postprocess.archives_removed"));
    let steps = stopped.steps().await;
    assert!(
        steps.iter().all(|step| !matches!(
            step.state,
            PostprocessState::Queued | PostprocessState::Running
        )),
        "{steps:?}"
    );

    assert_not_started_again(&stopped.database, stopped.temp.path(), stopped.package).await;
}

/// Another start, during which nothing happens to the package.
async fn assert_not_started_again(database: &Database, temp: &Path, package: PackageId) {
    database.recover_interrupted().await.expect("recover");
    let mut events = database.subscribe();
    restart(database, temp, package).await;

    let package = package.to_string();
    while let Ok(event) = events.try_recv() {
        assert!(
            event.kind != EventKind::PackageState || event.payload["package_id"] != package,
            "{event:?}"
        );
    }
}

async fn step_of(
    database: &Database,
    package: PackageId,
    kind: PostprocessKind,
) -> PostprocessStep {
    let steps = database.list_postprocess_steps(&package.to_string()).await;
    let step = steps
        .expect("steps")
        .into_iter()
        .find(|step| step.kind == kind);
    step.expect("the step")
}

#[tokio::test]
async fn a_package_stopped_after_its_par2_files_went_is_finished_once_and_not_started_again() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (database, package, folder) = repaired_package(temp.path()).await;
    {
        let guard = rd_core::failpoint::FailpointGuard::once("postprocess.after_par2_deleted");
        let inner = extraction_inner(&database, temp.path());
        let result =
            crate::package_job::run_package(&inner, package, ExtractionTrigger::Auto).await;
        assert!(result.is_err(), "the pipeline ran past its crash point");
        assert!(guard.fired(), "the crash point was never reached");
    }
    assert!(!folder.join("release.par2").exists());
    database.recover_interrupted().await.expect("recover");

    restart(&database, temp.path(), package).await;

    assert_eq!(
        package_state(&database, package).await,
        PackageState::Completed
    );
    assert_eq!(names_in(&folder), ["film.mkv", "payload.txt"]);
    let step = step_of(&database, package, PostprocessKind::DeletePar2).await;
    assert_eq!(step.state, PostprocessState::Completed);
    assert_eq!(step.code.as_deref(), Some("postprocess.par2_removed"));
    assert_eq!(step.params.get("count").map(String::as_str), Some("2"));
    assert_not_started_again(&database, temp.path(), package).await;
}

/// A failed package waits for a person: no step of it stays open, and one a version before
/// RD-1650-31 left open starts nothing either.
#[tokio::test]
async fn a_package_whose_unpack_failed_is_not_started_again() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), json!({ "default_level": "delete" })).await;
    let folder = temp.path().join("dl");
    let broken = ("a.zip", b"no archive".to_vec());
    let package = seed_archives(&database, &folder, None, &[broken]).await;
    let inner = extraction_inner(&database, temp.path());
    crate::package_job::run_package(&inner, package, ExtractionTrigger::Auto)
        .await
        .expect("the pipeline");

    let failed = package_state(&database, package).await;
    assert_eq!(failed, PackageState::Failed);
    for kind in [PostprocessKind::DeleteArchives, PostprocessKind::Cleanup] {
        let step = step_of(&database, package, kind).await;
        assert_eq!(step.state, PostprocessState::Skipped, "{step:?}");
        assert_eq!(step.code.as_deref(), Some("postprocess.not_run"));
    }
    assert_not_started_again(&database, temp.path(), package).await;

    let step = step_of(&database, package, PostprocessKind::DeleteArchives).await;
    let owner = package.to_string();
    let queued = PostprocessState::Queued;
    database
        .checkpoint_postprocess(owner, step.kind, step.source_path, queued, None, None)
        .await
        .expect("the step");
    assert_not_started_again(&database, temp.path(), package).await;
    assert!(folder.join("a.zip").exists());
}

/// `level1.zip ⊃ level2.zip ⊃ level3.zip ⊃ payload.txt`, stopped once the first is gone and again
/// further in. The archives of others in the folder stay as they are.
#[tokio::test]
async fn inner_archives_are_unpacked_after_a_stop_with_the_outer_one_gone() {
    for (at, skip) in [
        (AFTER, 0),
        ("postprocess.before_unpack_recorded", 1),
        (BEFORE, 1),
        (AFTER, 1),
    ] {
        let settings = json!({ "default_level": "delete", "recursive_unpack": true });
        let archive = ("level1.zip", nested_zip(3));
        let stopped = Stopped::at(at, skip, settings, &[archive]).await;
        assert!(!stopped.folder.join("level1.zip").exists());
        assert!(!stopped.folder.join("payload.txt").exists());

        stopped.go_on(stopped.disk()).await;

        assert_eq!(
            names_in(&stopped.folder),
            ["mine.zip", "payload.txt", "theirs.zip"],
            "stopped at {at}, {skip}"
        );
        assert_eq!(stopped.result().await, Some(ExtractionResult::Success));
        let steps = stopped.steps().await;
        assert!(
            steps
                .iter()
                .all(|step| step.state == PostprocessState::Completed),
            "{steps:?}"
        );
    }
}

/// An inner archive goes on beside itself after a stop, wherever its unpack was stopped.
#[tokio::test]
async fn an_inner_archive_in_a_folder_is_unpacked_beside_itself_after_a_stop() {
    for (at, skip) in [
        (AFTER, 0),
        ("postprocess.before_unpack_moved", 1),
        ("postprocess.before_unpack_recorded", 1),
        (BEFORE, 1),
        (AFTER, 1),
    ] {
        let settings = json!({ "default_level": "delete", "recursive_unpack": true });
        let inner = zip_of(&[("payload.txt", b"payload")]);
        let outer = zip_of(&[("CD1/inner.zip", &inner), ("CD1/cover.txt", b"cover")]);
        let stopped = Stopped::at(at, skip, settings, &[("outer.zip", outer)]).await;

        stopped.go_on(stopped.disk()).await;

        assert_eq!(
            names_in(&stopped.folder),
            ["CD1", "mine.zip", "theirs.zip"],
            "stopped at {at}, {skip}"
        );
        assert_eq!(
            names_in(&stopped.folder.join("CD1")),
            ["cover.txt", "payload.txt"],
            "stopped at {at}, {skip}"
        );
    }
}
