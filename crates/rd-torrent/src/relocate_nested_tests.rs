//! A move whose folders are one inside the other by a second way there (RD-1660-02). A link
//! stands for the second way; a drive or share that is mounted twice looks the same to the move.

use std::{
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

use super::{place_all, tests::Seed};
use crate::registry::TorrentPhase;

/// Makes the torrent list `a.bin` and `sub/a.bin`, of which only the first is on disk, as after a
/// file was deselected: inside `sub`, the first has the name of the second.
async fn with_two_of_one_name(seed: &Seed) {
    seed.service
        .update_job_state(seed.id, |state| {
            let metadata = state.metadata.as_mut().expect("metadata");
            metadata.files[1].path = vec!["sub".to_owned(), "a.bin".to_owned()];
        })
        .await
        .expect("store the file list");
    std::fs::remove_file(seed.from.join("sub").join("b.bin")).expect("deselected file");
}

fn holds_a(folder: &Path) -> bool {
    std::fs::read(folder.join("a.bin")).ok().as_deref() == Some(b"a".as_slice())
}

/// Every name in `folder`, sorted.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .expect("read the folder")
        .map(|entry| {
            let entry = entry.expect("entry");
            entry.file_name().to_string_lossy().into_owned()
        })
        .collect();
    names.sort();
    names
}

/// A link named like the package, as the second way to `folder`.
fn second_way(seed: &Seed, folder: &Path) -> PathBuf {
    let elsewhere = seed.scratch.0.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).expect("folder of the link");
    let link = elsewhere.join("Release");
    symlink(folder, &link).expect("link");
    link
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_target_that_is_a_folder_of_the_torrent_loses_no_file() {
    let seed = Seed::new().await;
    with_two_of_one_name(&seed).await;
    let to = second_way(&seed, &seed.from.join("sub"));

    let moved = seed.service.relocate(seed.id, to).await;

    assert!(
        holds_a(&seed.destination().await),
        "the file is not where the package says"
    );
    assert!(moved.is_err(), "the move into its own folder was accepted");
    assert_eq!(seed.destination().await, seed.from);
    assert_eq!(seed.phase().await, Some(TorrentPhase::Seeding));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_target_inside_the_source_is_refused_and_leaves_nothing_behind() {
    let seed = Seed::new().await;
    let to = second_way(&seed, &seed.from)
        .join("archive")
        .join("Release");

    let moved = seed.service.relocate(seed.id, to).await;

    assert!(moved.is_err(), "the move into its own folder was accepted");
    assert!(Seed::holds_both(&seed.from), "a file left the folder");
    assert_eq!(names(&seed.from), ["a.bin", "sub"]);
    assert_eq!(seed.destination().await, seed.from);
    assert!(seed.service.job_state(seed.id).await.relocation.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_inside_the_target_is_refused() {
    let seed = Seed::new().await;
    let to = second_way(&seed, seed.from.parent().expect("downloads"));

    let moved = seed.service.relocate(seed.id, to).await;

    assert!(moved.is_err(), "the folder around the torrent was accepted");
    assert!(Seed::holds_both(&seed.from), "a file left the folder");
    assert_eq!(seed.destination().await, seed.from);
}

/// Here neither folder lies in the other: a folder of the torrent is a link that leads out of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_target_one_of_the_torrents_folders_leads_to_loses_no_file() {
    let seed = Seed::new().await;
    with_two_of_one_name(&seed).await;
    std::fs::create_dir_all(&seed.to).expect("target");
    std::fs::remove_dir(seed.from.join("sub")).expect("empty folder");
    symlink(&seed.to, seed.from.join("sub")).expect("link");

    let moved = seed.service.relocate(seed.id, seed.to.clone()).await;

    assert!(
        holds_a(&seed.destination().await),
        "the file is not where the package says"
    );
    assert!(moved.is_err(), "the move was accepted");
}

/// Stopped on either side of the commit, and by the next start one folder leads into the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_move_whose_folders_became_nested_loses_no_file() {
    for committed in [false, true] {
        let seed = Seed::new().await;
        with_two_of_one_name(&seed).await;
        let relocation = seed
            .service
            .begin_relocation(seed.id, seed.to.clone())
            .await
            .expect("begin the move");
        place_all(&relocation).await.expect("place the files");
        if committed {
            seed.service.commit(&relocation).await.expect("commit");
        }
        seed.service.inner.gates.end_relocation(seed.id);
        std::fs::remove_dir(seed.from.join("sub")).expect("empty folder");
        symlink(&seed.to, seed.from.join("sub")).expect("link");

        seed.service.recover().await.expect("recover");

        assert!(
            holds_a(&seed.destination().await),
            "committed {committed}: the file is not where the package says"
        );
        let state = seed.service.job_state(seed.id).await;
        assert!(state.relocation.is_none(), "the journal was not cleared");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_into_a_folder_beside_the_source_works() {
    let seed = Seed::new().await;
    let downloads = seed.from.parent().expect("downloads").to_path_buf();
    let to = downloads.join("archive").join("Release");

    seed.service
        .relocate(seed.id, to.clone())
        .await
        .expect("move");

    assert!(Seed::holds_both(&to), "the files did not arrive");
    assert_eq!(names(&to), ["a.bin", "sub"], "something else is there");
    assert!(!seed.from.exists(), "something is left in the old folder");
    assert_eq!(seed.destination().await, to);
}
