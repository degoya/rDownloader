//! Crash and restart between a package's folder at the upload destination being recorded and the
//! first byte going there (RD-1650-22, recovery matrix).

use rd_core::{PackageState, PostprocessState};

use crate::{
    ExtractionTrigger,
    tests::extraction_inner,
    upload_folder_tests::{RCLONE, Shelf},
};

/// `postprocess.after_upload_folder_recorded`: the folder is the package's, and nothing is in it.
#[tokio::test]
async fn an_upload_stopped_before_its_first_byte_keeps_its_folder() {
    let shelf = Shelf::new(RCLONE).await;
    let first = shelf.package("Release", "a", "first").await;
    {
        let guard =
            rd_core::failpoint::FailpointGuard::once("postprocess.after_upload_folder_recorded");
        let inner = extraction_inner(&shelf.database, shelf.temp.path());
        let result =
            crate::package_job::run_package(&inner, first, ExtractionTrigger::Manual).await;
        assert!(result.is_err(), "the upload went past its crash point");
        assert!(guard.fired(), "the crash point was never reached");
    }
    shelf.assert_films(&[]);
    shelf.assert_local("a", "first");
    let state = shelf.database.get_package(first).await.expect("package");
    assert_eq!(
        state.expect("package exists").state,
        PackageState::Postprocessing
    );

    // Another package of the name comes before the first one goes on.
    let second = shelf.package("Release", "b", "second").await;
    shelf.upload(second).await;
    shelf.assert_films(&[("Release (2)", "second")]);

    let step = shelf.resume(first).await;
    assert_eq!(step.state, PostprocessState::Completed, "{step:?}");
    shelf.assert_films(&[("Release", "first"), ("Release (2)", "second")]);
}
