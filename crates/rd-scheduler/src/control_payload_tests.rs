//! The payload helper (RD-1540-05, RD-1540-06): only a finished row has one, only below its
//! package folder, and a finished torrent's is its selected file list.

use std::path::Path;

use rd_core::{
    ByteCount, DownloadFile, DownloadKind, DownloadState, Failure, FailureKind, TorrentFileEntry,
    TorrentJobState, TorrentMetadataInfo,
};

use super::super::tests::{paused_package, paused_package_of};
use rd_files::plain_name;

use super::{Payload, stored_name};
use crate::SchedulerHandle;

/// Finishes the paused row under `name`, the way a runner's completion is written.
pub(super) async fn complete_as(scheduler: &SchedulerHandle, file: &DownloadFile, name: &str) {
    for state in [DownloadState::Downloading, DownloadState::Verifying] {
        scheduler
            .database
            .transition_download(file.id, state)
            .await
            .expect("transition");
    }
    scheduler
        .database
        .complete_download(file.id, name.to_owned(), None)
        .await
        .expect("complete");
}

async fn row(scheduler: &SchedulerHandle, file: &DownloadFile) -> DownloadFile {
    scheduler
        .database
        .get_download(file.id)
        .await
        .expect("read")
        .expect("the row")
}

pub(super) async fn write(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await.expect("folder");
    }
    tokio::fs::write(path, bytes).await.expect("file");
}

/// A torrent state whose metadata lists `paths`, every file selected.
pub(super) fn torrent_state(paths: &[&[&str]]) -> TorrentJobState {
    let files = paths
        .iter()
        .enumerate()
        .map(|(index, path)| TorrentFileEntry {
            index: u32::try_from(index).expect("index"),
            path: path.iter().map(|part| (*part).to_owned()).collect(),
            length: ByteCount::new(4).expect("length"),
        })
        .collect::<Vec<_>>();
    let total = u64::try_from(files.len()).expect("count") * 4;
    TorrentJobState {
        metadata: Some(TorrentMetadataInfo {
            info_hash: "0123456789abcdef0123456789abcdef01234567".to_owned(),
            name: "Release".to_owned(),
            total_bytes: ByteCount::new(total).expect("total"),
            piece_length: 16_384,
            piece_count: 1,
            private: false,
            files,
            trackers: Vec::new(),
            web_seeds: Vec::new(),
        }),
        ..TorrentJobState::default()
    }
}

#[test]
fn only_one_plain_component_is_stored_as_it_is() {
    for name in ["file.bin", "Show S01E01.mkv", ".hidden"] {
        assert!(plain_name(name), "{name}");
        assert_eq!(stored_name(name), name);
    }
    for name in ["../x", "/abs/x", "a/b", "..", ".", "", "sub/../x", "a/."] {
        assert!(!plain_name(name), "{name}");
        let stored = stored_name(name);
        assert!(plain_name(&stored), "{name:?} was stored as {stored:?}");
        assert_ne!(stored, name);
    }
}

/// The collision rule's "skip" leaves the row failed under the name of the file that was
/// already there. That file is a stranger's: no payload, and "delete files" leaves it.
#[tokio::test]
async fn a_row_that_never_finished_has_no_payload_and_keeps_the_strangers_file() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, destination) = paused_package(temporary.path()).await;
    let stranger = destination.join(&file.file_name);
    write(&stranger, b"somebody else's").await;
    scheduler
        .database
        .transition_download(file.id, DownloadState::Downloading)
        .await
        .expect("downloading");
    scheduler
        .database
        .record_failure(
            file.id,
            Failure::coded(
                FailureKind::Permanent,
                rd_core::CODE_COLLISION_SKIPPED,
                "the file name is taken and the collision policy is skip".to_owned(),
            ),
            None,
        )
        .await
        .expect("skipped");
    let skipped = row(&scheduler, &file).await;
    assert_eq!(skipped.state, DownloadState::Failed);
    assert!(Payload::of(&skipped, &destination, None).is_none());

    scheduler.discard_all(file.id).await.expect("discard all");
    assert!(stranger.exists(), "the stranger's file was deleted");
}

/// A finished row whose stored name would leave the package folder (an unchecked torrent name
/// before RD-1540-05): nothing of it is deleted, nothing moved.
#[tokio::test]
async fn a_payload_outside_the_package_folder_is_neither_deleted_nor_moved() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, destination) = paused_package(temporary.path()).await;
    tokio::fs::create_dir_all(&destination)
        .await
        .expect("package folder");
    let outside = temporary.path().join("storage").join("outside.bin");
    write(&outside, b"not the package's").await;
    complete_as(&scheduler, &file, "../outside.bin").await;
    let finished = row(&scheduler, &file).await;
    let payload = Payload::of(&finished, &destination, None).expect("a finished row");
    assert!(payload.entries().is_empty(), "{:?}", payload.entries());
    assert!(payload.single(&finished.file_name).is_none());

    scheduler.discard_all(file.id).await.expect("discard all");
    assert!(
        outside.exists(),
        "a file outside the package folder was deleted"
    );

    let new = temporary.path().join("updates").join("Example Package");
    scheduler
        .database
        .update_packages(
            vec![file.package_id],
            rd_db::PackageChange {
                category: Some(rd_db::CategoryAssignment {
                    category_id: None,
                    destinations: std::collections::HashMap::from([(
                        file.package_id,
                        new.to_string_lossy().into_owned(),
                    )]),
                }),
                ..Default::default()
            },
        )
        .await
        .expect("category change");
    scheduler
        .relocate_package(file.package_id)
        .await
        .expect("relocate");
    assert!(
        outside.exists(),
        "a file outside the package folder was moved"
    );
    assert!(!new.join("outside.bin").exists());
}

/// RD-1540-06: a finished torrent is out of the engine's session, and its files lie in the
/// package folder directly, not below the torrent's name. "Delete files" takes them from the
/// metadata's list, and the folder they emptied; removing the files' data partially does not.
#[tokio::test]
async fn delete_files_takes_a_finished_torrents_files_and_their_emptied_folder() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, destination) =
        paused_package_of(temporary.path(), DownloadKind::Torrent).await;
    scheduler
        .database
        .set_download_torrent_state(
            file.id,
            torrent_state(&[&["Season", "a.bin"], &["Season", "b.bin"]]),
        )
        .await
        .expect("torrent state");
    complete_as(&scheduler, &file, "Release").await;
    let first = destination.join("Season").join("a.bin");
    let second = destination.join("Season").join("b.bin");
    write(&first, b"aaaa").await;
    write(&second, b"bbbb").await;

    scheduler
        .discard_partial(file.id)
        .await
        .expect("discard partial");
    assert!(
        first.exists() && second.exists(),
        "finished files are not partial data"
    );

    scheduler.discard_all(file.id).await.expect("discard all");
    assert!(!first.exists(), "{} stayed", first.display());
    assert!(!second.exists(), "{} stayed", second.display());
    assert!(
        !destination.join("Season").exists(),
        "the emptied folder stayed"
    );
}

/// Without "delete files" a removed torrent's files stay where they are.
#[tokio::test]
async fn a_torrent_removed_without_its_files_keeps_them() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, destination) =
        paused_package_of(temporary.path(), DownloadKind::Torrent).await;
    scheduler
        .database
        .set_download_torrent_state(
            file.id,
            torrent_state(&[&["Season", "a.bin"], &["Season", "b.bin"]]),
        )
        .await
        .expect("torrent state");
    complete_as(&scheduler, &file, "Release").await;
    let first = destination.join("Season").join("a.bin");
    let second = destination.join("Season").join("b.bin");
    write(&first, b"aaaa").await;
    write(&second, b"bbbb").await;

    scheduler.remove(file.id).await.expect("remove");
    assert!(first.exists() && second.exists(), "a removal kept no files");
}

/// Metadata that names a path outside the package folder, directly or through a symlinked
/// subfolder, deletes nothing there; the torrent's own file still goes.
#[tokio::test]
async fn a_torrent_file_outside_the_package_folder_is_not_deleted() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, destination) =
        paused_package_of(temporary.path(), DownloadKind::Torrent).await;
    let elsewhere = temporary.path().join("elsewhere");
    let escaped = temporary.path().join("storage").join("evil.bin");
    let behind_link = elsewhere.join("victim.bin");
    write(&escaped, b"not the torrent's").await;
    write(&behind_link, b"not the torrent's").await;
    let own = destination.join("Season").join("a.bin");
    write(&own, b"aaaa").await;
    #[cfg(unix)]
    tokio::fs::symlink(&elsewhere, destination.join("Linked"))
        .await
        .expect("symlink");
    scheduler
        .database
        .set_download_torrent_state(
            file.id,
            torrent_state(&[
                &["..", "evil.bin"],
                &["Linked", "victim.bin"],
                &["Season", "a.bin"],
            ]),
        )
        .await
        .expect("torrent state");
    complete_as(&scheduler, &file, "Release").await;
    let finished = row(&scheduler, &file).await;
    let torrent = scheduler
        .database
        .download_torrent_state(file.id)
        .await
        .expect("read")
        .expect("state");
    let payload = Payload::of(&finished, &destination, Some(&torrent)).expect("finished");
    assert_eq!(
        payload.entries(),
        [
            Path::new("Linked").join("victim.bin"),
            Path::new("Season").join("a.bin")
        ]
    );

    scheduler.discard_all(file.id).await.expect("discard all");
    assert!(
        escaped.exists(),
        "a file above the package folder was deleted"
    );
    assert!(
        behind_link.exists(),
        "a file behind a symlinked folder was deleted"
    );
    assert!(!own.exists(), "the torrent's own file stayed");
}
