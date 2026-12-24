//! Crash and restart of the post-processing pipeline (RD-180-12, recovery matrix).
//!
//! The crash point returns an error out of `run_package` without the job loop around it, so
//! nothing records the package as failed: what is left is exactly what a killed process leaves,
//! a package still `Postprocessing` and a step still `Running`. The restart is a new service
//! over the same database whose `recover` finds it, which is what every start runs.

use std::time::Duration;

use rd_core::{PackageId, PackageState, PostprocessKind, PostprocessState};
use rd_db::Database;

use crate::{
    ExtractionConfig, ExtractionService, ExtractionTrigger,
    tests::{extraction_inner, seed_nested_package, wait_until_finished, zip_bytes},
    unpack_same_names_tests::names_in,
    unpack_subfolder_tests::seed_archives,
};

pub(crate) async fn package_state(database: &Database, package_id: PackageId) -> PackageState {
    database
        .list_packages()
        .await
        .expect("packages")
        .into_iter()
        .find(|package| package.id == package_id)
        .expect("package")
        .state
}

async fn unpack_steps(database: &Database, package_id: PackageId) -> Vec<rd_core::PostprocessStep> {
    database
        .list_postprocess_steps(&package_id.to_string())
        .await
        .expect("steps")
        .into_iter()
        .filter(|step| step.kind == PostprocessKind::ExtractZip)
        .collect()
}

fn staging_left(directory: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(directory)
        .expect("package folder")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(rd_postprocess::STAGING_PREFIX))
        .collect()
}

/// What the next start does with the package a stop left: the rows a stop interrupted, then a new
/// service over the same database.
pub(crate) async fn restart(database: &Database, temp: &std::path::Path, package_id: PackageId) {
    database.recover_interrupted().await.expect("rows");
    let service = ExtractionService::start(
        database.clone(),
        ExtractionConfig {
            default_passwords_file: temp.join("passwords.txt"),
            rar_timeout: Duration::from_secs(5),
            default_scripts_directory: temp.join("scripts"),
            hold: rd_core::PostprocessHold::new(),
            quiet_hold: rd_core::PostprocessHold::new(),
            upload_limit: None,
        },
    );
    service.recover().await.expect("recover");
    tokio::time::timeout(Duration::from_secs(10), async {
        while package_state(database, package_id).await == PackageState::Postprocessing {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the restart finished the pipeline");
    wait_until_finished(&service, package_id).await;
    service.shutdown().await;
}

/// `postprocess.before_unpack_recorded`: the archive is unpacked, the step does not say so.
///
/// The restart also finds the staging directory an extraction killed half way leaves behind
/// (Axis B's case, planted here by hand): the rerun removes it rather than leaving partial
/// output in the package folder for good.
#[tokio::test]
async fn an_unpack_stopped_before_its_step_was_recorded_is_unpacked_again_by_the_next_start() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = Database::open(temp.path().join("extract.sqlite"))
        .await
        .expect("database");
    let destination = temp.path().join("dl");
    let package_id = seed_nested_package(&database, &destination, 1).await;

    {
        let guard = rd_core::failpoint::FailpointGuard::once("postprocess.before_unpack_recorded");
        let inner = extraction_inner(&database, temp.path());
        let result =
            crate::package_job::run_package(&inner, package_id, ExtractionTrigger::Auto).await;
        assert!(result.is_err(), "the pipeline ran past its crash point");
        assert!(guard.fired(), "the crash point was never reached");
    }
    // What the stop left: the payload on disk, a step that never finished, a package that
    // still says it is being post-processed.
    assert_eq!(
        std::fs::read(destination.join("payload.txt")).ok(),
        Some(b"payload".to_vec())
    );
    let steps = unpack_steps(&database, package_id).await;
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert_eq!(steps[0].state, PostprocessState::Running);
    assert_eq!(
        package_state(&database, package_id).await,
        PackageState::Postprocessing
    );
    let killed = destination.join(format!("{}killed", rd_postprocess::STAGING_PREFIX));
    std::fs::create_dir_all(&killed).expect("staging");
    std::fs::write(killed.join("payload.txt"), b"pay").expect("partial output");

    restart(&database, temp.path(), package_id).await;

    assert_eq!(
        package_state(&database, package_id).await,
        PackageState::Completed
    );
    // The same bytes an uninterrupted run produces, one step for the set, nothing staged.
    assert_eq!(
        std::fs::read(destination.join("payload.txt")).ok(),
        Some(b"payload".to_vec())
    );
    let steps = unpack_steps(&database, package_id).await;
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert_eq!(steps[0].state, PostprocessState::Completed);
    assert!(
        staging_left(&destination).is_empty(),
        "{:?}",
        staging_left(&destination)
    );
}

/// The same stop for an archive that holds a file of its own name (RD-1650-06): the content got a
/// free name before the stop, and the rerun finds it there again instead of adding another.
#[tokio::test]
async fn content_named_like_its_archive_is_there_once_after_a_stop_and_a_restart() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = Database::open(temp.path().join("extract.sqlite"))
        .await
        .expect("database");
    let destination = temp.path().join("dl");
    let archive = zip_bytes("a.zip", b"content");
    let package_id =
        seed_archives(&database, &destination, None, &[("a.zip", archive.clone())]).await;

    {
        let guard = rd_core::failpoint::FailpointGuard::once("postprocess.before_unpack_recorded");
        let inner = extraction_inner(&database, temp.path());
        let result =
            crate::package_job::run_package(&inner, package_id, ExtractionTrigger::Auto).await;
        assert!(result.is_err(), "the pipeline ran past its crash point");
        assert!(guard.fired(), "the crash point was never reached");
    }
    restart(&database, temp.path(), package_id).await;

    assert_eq!(
        package_state(&database, package_id).await,
        PackageState::Completed
    );
    assert_eq!(names_in(&destination), ["a (1).zip", "a.zip"]);
    assert_eq!(
        std::fs::read(destination.join("a (1).zip")).ok(),
        Some(b"content".to_vec())
    );
    assert_eq!(std::fs::read(destination.join("a.zip")).ok(), Some(archive));
}

/// `postprocess.before_unpack_moved`: the step says which files will be the archive's, and none
/// of them is there yet.
///
/// The second of two archives with a file of one name is stopped, and what a power cut leaves of
/// the file it was moving is planted. The record names it as that archive's own, so the restart
/// replaces it; the first archive, which is not unpacked again, keeps its file.
#[tokio::test]
async fn a_file_cut_short_while_it_was_moved_is_replaced_and_not_kept_beside_the_new_one() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = Database::open(temp.path().join("extract.sqlite"))
        .await
        .expect("database");
    let destination = temp.path().join("dl");
    let archives = [
        ("a.zip", zip_bytes("info.txt", b"from a")),
        ("b.zip", zip_bytes("info.txt", b"from b")),
    ];
    let package_id = seed_archives(&database, &destination, None, &archives).await;

    {
        let guard = rd_core::failpoint::FailpointGuard::after("postprocess.before_unpack_moved", 1);
        let inner = extraction_inner(&database, temp.path());
        let result =
            crate::package_job::run_package(&inner, package_id, ExtractionTrigger::Auto).await;
        assert!(result.is_err(), "the pipeline ran past its crash point");
        assert!(guard.fired(), "the crash point was never reached");
    }
    let other = destination.join("info (1).txt");
    assert!(!other.exists(), "nothing is moved before the record");
    std::fs::write(&other, b"fro").expect("a file cut short");
    restart(&database, temp.path(), package_id).await;

    let steps = unpack_steps(&database, package_id).await;
    assert_eq!(
        package_state(&database, package_id).await,
        PackageState::Completed,
        "{steps:?}"
    );
    assert_eq!(
        names_in(&destination),
        ["a.zip", "b.zip", "info (1).txt", "info.txt"]
    );
    assert_eq!(
        std::fs::read(destination.join("info.txt")).ok(),
        Some(b"from a".to_vec())
    );
    assert_eq!(std::fs::read(&other).ok(), Some(b"from b".to_vec()));
}
