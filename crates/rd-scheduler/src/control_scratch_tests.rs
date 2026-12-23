//! Which scratch files a reset or a discard takes for a file's own.

use std::path::Path;

use rd_core::{DownloadFile, DownloadState};
use rd_db::FolderFile;

use super::super::tests::paused_package;
use super::{discard_scratch_files, scratch_files};

async fn discard(destination: &Path, file: &DownloadFile, neighbours: &[FolderFile]) {
    let found = scratch_files(&destination.to_string_lossy(), file)
        .await
        .expect("find");
    discard_scratch_files(file, &found, neighbours)
        .await
        .expect("discard");
}

/// `Episode 1` resetting must not take `Episode 10`'s or `Episode 1.5`'s stream fragments
/// with it; its own fragments and resume state go.
#[tokio::test]
async fn a_reset_discards_only_its_own_scratch_files() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (_scheduler, file, destination) = paused_package(temporary.path()).await;
    tokio::fs::create_dir_all(&destination)
        .await
        .expect("destination");
    let named = |name: &str, state: DownloadState| FolderFile {
        file_name: name.to_owned(),
        state,
    };
    let own = DownloadFile {
        file_name: "Episode 1.mp4".to_owned(),
        ..file
    };
    let neighbours = [
        named("Episode 10.mp4", DownloadState::Downloading),
        named("Episode 1.5.mp4", DownloadState::Paused),
    ];
    let names = [
        "Episode 1.f137.mp4.part",
        "Episode 1.info.json.ytdl",
        "Episode 10.f137.mp4.part",
        "Episode 10.info.json.ytdl",
        "Episode 1.5.f137.mp4.part",
        "Episode 1.mp4",
    ];
    for name in names {
        tokio::fs::write(destination.join(name), b"x")
            .await
            .expect("scratch file");
    }

    discard(&destination, &own, &neighbours).await;

    let left = |name: &str| destination.join(name).exists();
    assert!(!left("Episode 1.f137.mp4.part"));
    assert!(!left("Episode 1.info.json.ytdl"));
    assert!(left("Episode 10.f137.mp4.part"), "a neighbour's fragment");
    assert!(
        left("Episode 10.info.json.ytdl"),
        "a neighbour's resume state"
    );
    assert!(
        left("Episode 1.5.f137.mp4.part"),
        "a longer stem's fragment"
    );
    assert!(left("Episode 1.mp4"), "downloaded data");

    // The same stem, still running: its fragments cannot be told apart from ours.
    tokio::fs::write(destination.join("Episode 1.f137.mp4.part"), b"x")
        .await
        .expect("scratch file");
    let running = [named("Episode 1.mkv", DownloadState::Downloading)];
    discard(&destination, &own, &running).await;
    assert!(
        left("Episode 1.f137.mp4.part"),
        "a running namesake's fragment"
    );
}
