//! RD-1400-06: a Usenet package with a file that is missing or has holes is finished only when
//! PAR2 judged it. An automation client imports whatever reads as completed.

use rd_core::{
    DownloadState, Failure, FailureKind, NzbSegmentState, PackageState, PostprocessKind,
};
use rd_db::Database;

use crate::{ExtractionTrigger, tests::extraction_inner};

/// How a file of the fixture ended.
#[derive(Clone, Copy)]
enum End {
    Whole,
    /// Assembled with zeros where an article no server had belongs.
    Holes,
    Failed(&'static str),
}

/// Downloads a package of `files` to the given ends, optionally leaves the record of a PAR2
/// check that succeeded, and says what one pass of the pipeline makes of it.
async fn outcome(files: &[(&str, End)], judged: bool) -> PackageState {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = Database::open(temp.path().join("extract.sqlite"))
        .await
        .expect("database");
    let import = database
        .add_nzb_import(rd_db::NewNzbImport {
            name: "release.nzb".to_owned(),
            sha256: "ef".repeat(32),
            category_id: None,
            source: rd_core::IngressSource::Manual,
            priority: None,
            import_mode: rd_core::ImportMode::Enqueue,
            source_path: None,
            password: None,
            announce_arrival: false,
            files: files
                .iter()
                .map(|(name, _)| rd_db::NewNzbFile {
                    subject: (*name).to_owned(),
                    poster: "fixture".to_owned(),
                    groups: vec!["alt.binaries.test".to_owned()],
                    segments: vec![rd_db::NewNzbSegment {
                        number: 1,
                        bytes: 128,
                        message_id: format!("{name}@example.test"),
                    }],
                })
                .collect(),
        })
        .await
        .expect("NZB import");
    let package = database
        .enqueue_nzb_import(
            import.id,
            temp.path().join("usenet"),
            rd_core::DownloadPriority::Normal,
            false,
        )
        .await
        .expect("enqueue as package");
    std::fs::create_dir_all(&package.destination).expect("destination");
    let segments = database.list_nzb_files(import.id).await.expect("NZB files");
    for row in database
        .downloads_for_package(package.id)
        .await
        .expect("rows")
    {
        let (name, end) = files
            .iter()
            .find(|(name, _)| *name == row.file_name)
            .expect("a file of the fixture");
        for state in [DownloadState::Resolving, DownloadState::Downloading] {
            database
                .transition_download(row.id, state)
                .await
                .expect("transition");
        }
        if let End::Failed(code) = end {
            let failure = Failure::coded(FailureKind::Permanent, code, "fixture");
            database
                .record_failure(row.id, failure, None)
                .await
                .expect("failure");
            continue;
        }
        std::fs::write(
            std::path::Path::new(&package.destination).join(name),
            b"payload",
        )
        .expect("file");
        if matches!(end, End::Holes) {
            let file = segments
                .iter()
                .find(|file| Some(file.id) == row.nzb_file_id)
                .expect("NZB file");
            database
                .set_nzb_segment_state(file.segments[0].id, NzbSegmentState::Failed, None)
                .await
                .expect("segment");
        }
        for state in [DownloadState::Verifying, DownloadState::Completed] {
            database
                .transition_download(row.id, state)
                .await
                .expect("transition");
        }
    }
    let inner = extraction_inner(&database, temp.path());
    if judged {
        crate::steps::checkpoint(
            &inner,
            &package.id.to_string(),
            PostprocessKind::Par2,
            "release.par2",
            rd_core::PostprocessState::Completed,
            None,
            None,
        )
        .await
        .expect("PAR2 step");
    }
    crate::package_job::run_package(&inner, package.id, ExtractionTrigger::Auto)
        .await
        .expect("one pass");
    database
        .get_package(package.id)
        .await
        .expect("package")
        .expect("package exists")
        .state
}

const NO_PAR2: End = End::Failed("usenet.segments_missing_no_par2");
const LOST_VOLUME: End = End::Failed("usenet.recovery_unavailable");

#[tokio::test]
async fn a_video_with_holes_and_no_par2_is_not_finished() {
    let files = [("show.mkv", NO_PAR2), ("show.nfo", End::Whole)];
    assert_eq!(outcome(&files, false).await, PackageState::Failed);
}

#[tokio::test]
async fn a_lost_archive_part_without_par2_is_not_finished() {
    let files = [
        ("show.7z.001", End::Failed("usenet.all_segments_missing")),
        ("show.7z.002", End::Whole),
    ];
    assert_eq!(outcome(&files, false).await, PackageState::Failed);
}

/// The set names PAR2, so the file with holes goes to the repair - and there is none.
#[tokio::test]
async fn a_video_with_holes_whose_par2_is_lost_is_not_finished() {
    let files = [("show.mkv", End::Holes), ("release.par2", LOST_VOLUME)];
    assert_eq!(outcome(&files, false).await, PackageState::Failed);
}

/// Recovery data nobody needed is no defect.
#[tokio::test]
async fn a_whole_video_whose_par2_is_lost_is_finished() {
    let files = [("show.mkv", End::Whole), ("release.par2", LOST_VOLUME)];
    assert_eq!(outcome(&files, false).await, PackageState::Completed);
}

/// The verdict outlives its files: PAR2 repaired the package and was deleted, then it ran again.
#[tokio::test]
async fn a_repaired_video_stays_finished_without_its_par2_files() {
    let files = [("show.mkv", End::Holes), ("show.nfo", End::Whole)];
    assert_eq!(outcome(&files, true).await, PackageState::Completed);
}
