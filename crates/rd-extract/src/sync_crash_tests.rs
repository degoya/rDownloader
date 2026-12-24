//! A power cut right after the archives of a package were deleted (RD-1650-25, recovery matrix).
//!
//! The crash point stops the pipeline there; what a power cut does beyond that is played: every
//! file that was not synced with its whole content while the archive was there is emptied. That
//! proves the order the pipeline keeps. Whether a drive keeps what it acknowledged, no test here
//! can say, and neither can killing the process, which leaves the system's memory as it is.

use std::sync::Arc;

use rd_core::PackageState;
use serde_json::json;

use crate::{
    ExtractionTrigger,
    crash_tests::{package_state, restart},
    sync_job_tests::{Recorder, inner_with},
    unpack_same_names_tests::{names_in, read, zip_of},
    unpack_subfolder_tests::{database_with, seed_archives},
};

#[tokio::test]
async fn a_power_cut_after_the_archives_were_deleted_finds_every_file_whole() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), json!({ "default_level": "delete" })).await;
    let folder = temp.path().join("dl");
    let archive = zip_of(&[("film.mkv", b"film"), ("Extras/extra.txt", b"extra")]);
    let package = seed_archives(&database, &folder, None, &[("a.zip", archive)]).await;
    let disk = Arc::new(Recorder::of(&folder, &["a.zip"]));

    {
        let guard = rd_core::failpoint::FailpointGuard::once("postprocess.after_archives_deleted");
        let inner = inner_with(&database, temp.path(), Arc::clone(&disk));
        let result =
            crate::package_job::run_package(&inner, package, ExtractionTrigger::Auto).await;
        assert!(result.is_err(), "the pipeline ran past its crash point");
        assert!(guard.fired(), "the crash point was never reached");
    }
    assert!(!folder.join("a.zip").exists(), "the archive is deleted");
    for name in ["film.mkv", "Extras/extra.txt"] {
        let path = folder.join(name);
        let content = std::fs::read(&path).expect("unpacked file");
        let safe = disk
            .synced()
            .iter()
            .any(|one| one.path == path && one.content.as_ref() == Some(&content));
        if !safe {
            std::fs::write(&path, b"").expect("what a power cut leaves");
        }
    }

    restart(&database, temp.path(), package).await;

    assert_eq!(
        package_state(&database, package).await,
        PackageState::Completed
    );
    assert_eq!(names_in(&folder), ["Extras", "film.mkv"]);
    assert_eq!(read(&folder.join("film.mkv")), "film");
    assert_eq!(read(&folder.join("Extras/extra.txt")), "extra");
}
