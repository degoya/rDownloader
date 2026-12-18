//! What the host promotes after a backend calls a transfer complete (RD-1560-03): the length
//! on disk, never a remainder of an earlier attempt.

use rd_core::{DownloadFile, DownloadPackage};
use rd_files::PartFile;
use rd_plugin_host::{RemoteFile, TransferOutcome};
use rd_scheduler::RunOutcome;

use super::{PluginTransferRunner, destination, unfinished};

struct Fixture {
    runner: PluginTransferRunner,
    package: DownloadPackage,
    file: DownloadFile,
    _directory: tempfile::TempDir,
}

async fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_db::Database::open(directory.path().join("db.sqlite"))
        .await
        .expect("database");
    let package = database
        .create_package(rd_db::NewPackage {
            id: rd_core::PackageId::new(),
            name: "plugin transfer".to_owned(),
            destination: directory.path().join("package").display().to_string(),
            category_id: None,
            priority: Some(rd_core::DownloadPriority::default()),
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        })
        .await
        .expect("package");
    let file = database
        .create_download(rd_db::NewDownload {
            id: rd_core::DownloadId::new(),
            package_id: package.id,
            source: "example+tcp://127.0.0.1:9/file.bin".parse().expect("url"),
            file_name: "file.bin".to_owned(),
            total_bytes: None,
            expected_checksum: None,
            account_id: None,
            proxy_profile_id: None,
            auth_profile: rd_core::AuthProfileSelection::default(),
            initial_state: rd_core::DownloadState::Queued,
            kind: rd_core::DownloadKind::Plugin,
            media: None,
            remote_credential_id: None,
            mirror_group: None,
            enrichment: Vec::new(),
            replay: None,
            secret_fragment: None,
        })
        .await
        .expect("download");
    let backends = crate::TransferBackends::for_test(Vec::new(), true);
    Fixture {
        runner: PluginTransferRunner::new(backends, database, Vec::new()),
        package,
        file,
        _directory: directory,
    }
}

/// Not resumable, size unknown, an earlier attempt's bytes in the staging file: the new
/// attempt starts on an empty file and the promoted file has exactly the new length.
#[tokio::test]
async fn a_restart_without_resume_leaves_no_old_bytes_behind() {
    let Fixture {
        runner,
        package,
        file,
        _directory,
    } = fixture().await;
    let (root, part_path) = destination(&package, &file).await.expect("destination");
    tokio::fs::write(&part_path, b"an earlier, longer attempt")
        .await
        .expect("old bytes");
    let remote = RemoteFile {
        size: None,
        last_modified: None,
        resumable: false,
    };

    let committed = runner
        .resume_offset(&file, &remote, &part_path)
        .await
        .expect("a fresh start");
    assert_eq!(committed, 0);
    assert_eq!(rd_files::existing_bytes(&part_path).await, 0, "emptied");

    let part = PartFile::open(part_path.clone(), None)
        .await
        .expect("part file");
    part.write_at(0, b"new".to_vec()).await.expect("write");
    let outcome = runner
        .conclude(
            Ok(TransferOutcome::Complete {
                committed: 3,
                checkpoint: None,
            }),
            &file,
            &root,
            part,
            &remote,
            ("019d0000-0000-7000-8000-0000000000e1", "0.7.0"),
        )
        .await
        .expect("conclude");

    assert!(
        matches!(outcome, RunOutcome::Completed { .. }),
        "{outcome:?}"
    );
    let promoted = tokio::fs::read(root.path().join("file.bin"))
        .await
        .expect("promoted");
    assert_eq!(promoted, b"new");
}

/// A staging file longer than what the sink accepted is neither promoted nor kept.
#[tokio::test]
async fn a_file_longer_than_its_transfer_is_not_promoted() {
    let Fixture {
        runner,
        package,
        file,
        _directory,
    } = fixture().await;
    let (root, part_path) = destination(&package, &file).await.expect("destination");
    tokio::fs::write(&part_path, b"newOLDTAIL")
        .await
        .expect("bytes");
    let part = PartFile::open(part_path.clone(), None)
        .await
        .expect("part file");
    let remote = RemoteFile {
        size: None,
        last_modified: None,
        resumable: true,
    };

    let outcome = runner
        .conclude(
            Ok(TransferOutcome::Complete {
                committed: 3,
                checkpoint: None,
            }),
            &file,
            &root,
            part,
            &remote,
            ("019d0000-0000-7000-8000-0000000000e1", "0.7.0"),
        )
        .await
        .expect("conclude");

    let RunOutcome::Failed(failure) = outcome else {
        panic!("a longer file must fail, got {outcome:?}");
    };
    assert_eq!(
        failure.code.as_deref(),
        Some("plugin.transfer_length_mismatch")
    );
    assert!(!root.path().join("file.bin").exists(), "nothing promoted");
    assert!(!part_path.exists(), "the stray bytes are dropped");
}

#[test]
fn lengths_that_agree_promote() {
    assert!(unfinished(10, 10, Some(10)).is_none());
    assert!(unfinished(7, 7, None).is_none());
}

#[test]
fn a_short_file_is_continued_by_the_retry() {
    let (failure, stray) = unfinished(5, 5, Some(10)).expect("short");
    assert_eq!(failure.code.as_deref(), Some("plugin.transfer_incomplete"));
    assert!(!stray);
}

#[test]
fn a_long_file_is_begun_again() {
    let (failure, stray) = unfinished(10, 12, Some(10)).expect("long");
    assert_eq!(
        failure.code.as_deref(),
        Some("plugin.transfer_length_mismatch")
    );
    assert!(stray);
    assert!(unfinished(3, 9, None).expect("unknown size").1);
}
