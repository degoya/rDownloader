//! The shared staging half against a real database and a real disk.

use rd_core::{DownloadFile, DownloadKind, DownloadState};
use rd_db::{Database, NewDownload, NewPackage};
use rd_files::StorageRoot;
use rd_scheduler::RunOutcome;
use tokio::io::AsyncWriteExt;

use super::{Labels, Resume, Staging, TransferEnd};

/// Where a run continues: the row's checkpoint, never past it (RD-1560-18).
mod resume;

/// The labels are the caller's; any pair of constants exercises the shared code.
const LABELS: Labels = Labels {
    length_mismatch: "test.length_mismatch",
    length_mismatch_message: "The transfer did not deliver the expected number of bytes",
    stalled: "the test server stopped sending data",
    open_part: "open the partial test download",
    flush_part: "flush the test download",
};

struct Fixture {
    _directory: tempfile::TempDir,
    database: Database,
    root: StorageRoot,
    file: DownloadFile,
    part_path: std::path::PathBuf,
}

impl Fixture {
    async fn start() -> Self {
        let directory = tempfile::tempdir().expect("tempdir");
        let database = Database::open(directory.path().join("staging.sqlite3"))
            .await
            .expect("database");
        let destination = directory.path().join("downloads");
        tokio::fs::create_dir_all(&destination).await.expect("dir");
        let root = StorageRoot::download_destination(destination)
            .await
            .expect("root");
        let package_id = rd_core::PackageId::new();
        database
            .create_package(NewPackage {
                id: package_id,
                name: "staging".to_owned(),
                destination: root.path().to_string_lossy().into_owned(),
                category_id: None,
                priority: Some(rd_core::DownloadPriority::Normal),
                postprocess_level: None,
                script: None,
                enrichment: Vec::new(),
            })
            .await
            .expect("package");
        let file = database
            .create_download(NewDownload {
                id: rd_core::DownloadId::new(),
                package_id,
                source: "ftp://127.0.0.1/pub/movie.bin".parse().expect("url"),
                file_name: "movie.bin".to_owned(),
                total_bytes: None,
                expected_checksum: None,
                account_id: None,
                proxy_profile_id: None,
                auth_profile: rd_core::AuthProfileSelection::Auto,
                initial_state: DownloadState::Queued,
                kind: DownloadKind::Ftp,
                media: None,
                remote_credential_id: None,
                mirror_group: None,
                replay: None,
                enrichment: Vec::new(),
                secret_fragment: None,
            })
            .await
            .expect("download");
        let part_path = rd_files::part_path(&root, file.id)
            .await
            .expect("part path");
        Self {
            _directory: directory,
            database,
            root,
            file,
            part_path,
        }
    }

    async fn staging(&self, size: u64) -> Staging<'_> {
        Staging::open(
            &self.database,
            &self.file,
            &self.root,
            &self.part_path,
            size,
            LABELS,
        )
        .await
        .expect("staging")
    }

    /// The row's checkpoint, as a run records it once the bytes are synced.
    async fn checkpoint(&self, committed: u64, size: u64) {
        self.database
            .set_download_progress(self.file.id, committed, Some(size))
            .await
            .expect("checkpoint");
    }

    fn final_path(&self) -> std::path::PathBuf {
        self.root.path().join("movie.bin")
    }
}

/// Writes `bytes` into the staging file and hands back the open handle, the way a
/// finished read loop leaves it.
async fn part_with(staging: &Staging<'_>, bytes: &[u8]) -> tokio::fs::File {
    let mut sink = staging.open_part().await.expect("open part");
    sink.write_all(bytes).await.expect("write");
    sink
}

#[tokio::test]
async fn a_different_version_refuses_the_resume() {
    let fixture = Fixture::start().await;
    let fresh = fixture.staging(1000).await;
    assert!(matches!(
        fresh
            .plan_resume_validated(Some("\"v1\"".to_owned()), None)
            .await
            .expect("plan"),
        Resume::Fresh
    ));
    let sink = part_with(&fresh, &[7u8; 500]).await;
    sink.sync_all().await.expect("sync");
    fixture.checkpoint(500, 1000).await;

    // Same size, same time, another object behind the same key: appending its bytes to
    // the old ones would publish a file that is neither.
    let staging = fixture.staging(1000).await;
    assert!(matches!(
        staging
            .plan_resume_validated(Some("\"v2\"".to_owned()), None)
            .await
            .expect("plan"),
        Resume::Refused
    ));
    assert!(matches!(
        staging
            .plan_resume_validated(Some("\"v1\"".to_owned()), None)
            .await
            .expect("plan"),
        Resume::Continue
    ));
}

/// TR-03: a timestamp recorded for the bytes on disk that the server no longer reports — an
/// `MDTM` that failed this time — confirms nothing. Size alone used to be enough.
#[tokio::test]
async fn a_recorded_timestamp_the_server_no_longer_reports_refuses_the_resume() {
    const STAMP: &str = "2026-01-01T12:00:00+00:00";
    let fixture = Fixture::start().await;
    let fresh = fixture.staging(1000).await;
    assert!(matches!(
        fresh
            .plan_resume(Some(STAMP.to_owned()))
            .await
            .expect("plan"),
        Resume::Fresh
    ));
    let sink = part_with(&fresh, &[7u8; 500]).await;
    sink.sync_all().await.expect("sync");
    fixture.checkpoint(500, 1000).await;

    let staging = fixture.staging(1000).await;
    assert!(matches!(
        staging.plan_resume(None).await.expect("plan"),
        Resume::Refused
    ));
    assert!(matches!(
        staging
            .plan_resume(Some(STAMP.to_owned()))
            .await
            .expect("plan"),
        Resume::Continue
    ));
}

#[tokio::test]
async fn a_short_delivery_is_refused_and_the_partial_file_is_kept() {
    let fixture = Fixture::start().await;
    let staging = fixture.staging(1000).await;
    let sink = part_with(&staging, &[7u8; 900]).await;
    let outcome = staging
        .finish(sink, TransferEnd::Complete)
        .await
        .expect("finish");

    match outcome {
        RunOutcome::Failed(failure) => {
            assert_eq!(failure.code.as_deref(), Some(LABELS.length_mismatch));
        }
        other => panic!("a short delivery must be refused, got {other:?}"),
    }
    // Refusing must not throw away what was downloaded, and must not publish it.
    assert!(fixture.part_path.exists());
    assert!(!fixture.final_path().exists());
}

#[tokio::test]
async fn a_long_delivery_is_refused_rather_than_promoted() {
    let fixture = Fixture::start().await;
    // The defect this pins: a server that acknowledges a resume offset and then streams
    // from byte zero appends a second copy behind the part already on disk. Accepting
    // anything that merely reaches the announced size publishes that as the payload.
    let staging = fixture.staging(1000).await;
    let sink = part_with(&staging, &[7u8; 1400]).await;
    let outcome = staging
        .finish(sink, TransferEnd::Complete)
        .await
        .expect("finish");

    match outcome {
        RunOutcome::Failed(failure) => {
            assert_eq!(failure.code.as_deref(), Some(LABELS.length_mismatch));
        }
        other => panic!("a long delivery must be refused, got {other:?}"),
    }
    assert!(fixture.part_path.exists());
    assert!(!fixture.final_path().exists());
}

#[tokio::test]
async fn a_complete_delivery_is_synced_before_it_is_promoted() {
    let fixture = Fixture::start().await;
    let payload = vec![7u8; 1000];
    // Deliberately not flushed here: `finish` owns the sync, and the rename that
    // publishes the file must not happen before it. Renaming first would publish a
    // file whose tail is still in a buffer this process has not handed to the kernel.
    let staging = fixture.staging(1000).await;
    let sink = part_with(&staging, &payload).await;
    let outcome = staging
        .finish(sink, TransferEnd::Complete)
        .await
        .expect("finish");

    match outcome {
        RunOutcome::Completed { final_name } => assert_eq!(final_name, "movie.bin"),
        other => panic!("a complete delivery must be promoted, got {other:?}"),
    }
    let published = tokio::fs::read(fixture.final_path()).await.expect("final");
    assert_eq!(published, payload);
    // The staging file must not survive a completed transfer.
    assert!(!fixture.part_path.exists());
}

/// RA-TR-05: a stop records the part file's length, so a paused row does not lag behind what
/// is on disk by up to one checkpoint interval.
#[tokio::test]
async fn a_stop_records_what_is_on_disk() {
    let fixture = Fixture::start().await;
    let staging = fixture.staging(1000).await;
    let sink = part_with(&staging, &[7u8; 700]).await;
    let outcome = staging
        .finish(sink, TransferEnd::Stopped)
        .await
        .expect("finish");

    assert!(matches!(outcome, RunOutcome::Stopped), "{outcome:?}");
    let row = fixture
        .database
        .get_download(fixture.file.id)
        .await
        .expect("read")
        .expect("row");
    assert_eq!(row.committed_bytes.get(), 700);
    assert_eq!(row.total_bytes.map(|total| total.get()), Some(1000));
    assert!(fixture.part_path.exists(), "a stop keeps the part file");
    assert!(!fixture.final_path().exists());
}

/// Every crash point this crate owns has a case in the crate that arms it.
#[test]
fn every_transfer_file_crash_point_is_exercised_by_a_case() {
    let source = rd_testkit::crate_sources();
    for point in rd_crash_points::CRASH_POINTS
        .iter()
        .filter(|point| point.owner == "rd-transfer-file")
    {
        assert!(
            source.contains(&format!("FailpointGuard::once(\"{}\")", point.name)),
            "{} is registered but no case in this crate arms it",
            point.name
        );
    }
}
