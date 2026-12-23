//! A torrent move stopped on either side of its commit (RD-1100-10, recovery matrix).
//!
//! Both cases stop a seed's move at its crash point, start a second service over the same data
//! and let its `recover` settle the move. Within one filesystem every file is renamed, so each
//! case also puts back the state a move across two filesystems leaves — the original kept beside
//! its verified copy, a temporary copy beside a target — to show that it settles the same way.

use rd_core::failpoint::FailpointGuard;

use super::tests::Seed;
use crate::registry::TorrentPhase;

/// `torrent.before_relocation_commit`: the files are in the new folder, the package still names
/// the old one. The next start takes the move back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_stopped_before_its_commit_is_taken_back_by_the_next_start() {
    let mut seed = Seed::new().await;
    {
        let guard = FailpointGuard::once("torrent.before_relocation_commit");
        assert!(
            seed.service
                .relocate(seed.id, seed.to.clone())
                .await
                .is_err()
        );
        assert!(guard.fired(), "the crash point was never reached");
    }
    assert!(Seed::holds_both(&seed.to), "the files were not placed");
    assert_eq!(seed.destination().await, seed.from);
    assert!(
        seed.service.job_state(seed.id).await.relocation.is_some(),
        "the journal is what the next start goes by"
    );
    // A copy across filesystems keeps its original until the release, and a stop during a copy
    // leaves its temporary name.
    std::fs::create_dir_all(seed.from.join("sub")).expect("old folder");
    std::fs::copy(
        seed.to.join("sub").join("b.bin"),
        seed.from.join("sub").join("b.bin"),
    )
    .expect("original beside its copy");
    std::fs::write(rd_files::move_temporary_of(&seed.to.join("a.bin")), b"a")
        .expect("temporary copy");

    seed.restart().await;

    assert!(Seed::holds_both(&seed.from), "the files are not back");
    assert!(!seed.to.exists(), "something was left in the new folder");
    assert_eq!(seed.destination().await, seed.from);
    let state = seed.service.job_state(seed.id).await;
    assert!(state.relocation.is_none(), "the journal was not cleared");
    assert!(state.relocation_error.is_some(), "the reason was not kept");
    assert_eq!(seed.phase().await, Some(TorrentPhase::Seeding));
}

/// `torrent.after_relocation_commit`: the package names the new folder, the originals have not
/// been released. The next start finishes the move.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_stopped_after_its_commit_is_finished_by_the_next_start() {
    let mut seed = Seed::new().await;
    {
        let guard = FailpointGuard::once("torrent.after_relocation_commit");
        assert!(
            seed.service
                .relocate(seed.id, seed.to.clone())
                .await
                .is_err()
        );
        assert!(guard.fired(), "the crash point was never reached");
    }
    assert_eq!(seed.destination().await, seed.to);
    // The original of a copy across filesystems is still there until the release.
    std::fs::create_dir_all(&seed.from).expect("old folder");
    std::fs::copy(seed.to.join("a.bin"), seed.from.join("a.bin")).expect("original");

    seed.restart().await;

    assert!(
        Seed::holds_both(&seed.to),
        "the files are not in the new folder"
    );
    assert!(!seed.from.exists(), "the old folder is not empty");
    assert_eq!(seed.destination().await, seed.to);
    let state = seed.service.job_state(seed.id).await;
    assert!(state.relocation.is_none(), "the journal was not cleared");
    assert!(state.relocation_error.is_none());
    assert_eq!(seed.phase().await, Some(TorrentPhase::Seeding));
}

/// RD-1640-06: an original that is not what was copied is somebody's newer file. The move ends
/// and leaves it where it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_original_that_changed_since_its_copy_is_not_removed_by_the_next_start() {
    let mut seed = Seed::new().await;
    {
        let guard = FailpointGuard::once("torrent.after_relocation_commit");
        assert!(
            seed.service
                .relocate(seed.id, seed.to.clone())
                .await
                .is_err()
        );
        assert!(guard.fired(), "the crash point was never reached");
    }
    // The originals of a copy across filesystems; one was written to since.
    std::fs::create_dir_all(seed.from.join("sub")).expect("old folder");
    std::fs::write(seed.from.join("a.bin"), b"changed").expect("changed original");
    std::fs::write(seed.from.join("sub").join("b.bin"), b"b").expect("original");

    seed.restart().await;

    assert!(Seed::holds_both(&seed.to), "the moved files were touched");
    let kept = std::fs::read(seed.from.join("a.bin")).expect("the changed original is gone");
    assert_eq!(kept, b"changed");
    assert!(!seed.from.join("sub").exists(), "an original stayed behind");
    let state = seed.service.job_state(seed.id).await;
    assert!(state.relocation.is_none(), "the journal was not cleared");
}

/// RD-1640-10: by the next start the two folders are one, because somebody made a link of the
/// other. Neither end of the move may take the torrent's files for copies of themselves.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_move_whose_folders_became_one_keeps_the_files() {
    for point in [
        "torrent.before_relocation_commit",
        "torrent.after_relocation_commit",
    ] {
        let mut seed = Seed::new().await;
        {
            let guard = FailpointGuard::once(point);
            assert!(
                seed.service
                    .relocate(seed.id, seed.to.clone())
                    .await
                    .is_err()
            );
            assert!(guard.fired(), "the crash point was never reached");
        }
        let _ = std::fs::remove_dir_all(&seed.from);
        std::os::unix::fs::symlink(&seed.to, &seed.from).expect("link");

        seed.restart().await;

        assert!(Seed::holds_both(&seed.to), "{point}: the files are gone");
        let state = seed.service.job_state(seed.id).await;
        assert!(state.relocation.is_none(), "the journal was not cleared");
    }
}
