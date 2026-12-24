//! A recheck, a move and an add of one torrent in every order (RD-1660-06): whichever comes
//! second waits or is refused, and every file ends where the package says.

use std::{sync::Arc, time::Duration};

use futures_util::FutureExt as _;
use rd_core::DownloadState;

use super::{place_all, tests::Seed};
use crate::{registry::TorrentPhase, test_swarm::Swarm};

/// Longest a test waits for a state it asserts.
const WITHIN: Duration = Duration::from_secs(20);

/// Waits until the recheck asked for has reported.
async fn recheck_reports(seed: &Seed) {
    let deadline = tokio::time::Instant::now() + WITHIN;
    loop {
        let recheck = seed.service.job_state(seed.id).await.recheck;
        if recheck.is_some_and(|recheck| !recheck.is_pending()) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the check never reported"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Waits until the torrent is out of the registry, which is the first step out of the session.
async fn is_out(seed: &Seed) {
    let deadline = tokio::time::Instant::now() + WITHIN;
    while seed.phase().await.is_some() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the seed was not taken out"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// The torrent seeds again from where its package says, and is moved, checked and taken up as if
/// nothing had happened.
async fn works_again(seed: &Seed) {
    let deadline = tokio::time::Instant::now() + WITHIN;
    loop {
        let settled = !seed.service.is_relocating(seed.id).await
            && seed.service.job_state(seed.id).await.relocation.is_none();
        if settled && seed.phase().await == Some(TorrentPhase::Seeding) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the torrent stays out of reach"
        );
        // As the supervisor's own interval does, sooner.
        seed.service.nudge_seeding();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let folder = seed.destination().await;
    assert!(Seed::holds_both(&folder), "a file is not where it belongs");

    assert!(seed.service.recheck(seed.id).await.expect("recheck"));
    recheck_reports(seed).await;
    seed.service.take_up_seed(seed.id).await.expect("take up");
    let next = seed.scratch.0.join("next").join("Release");
    seed.service
        .relocate(seed.id, next.clone())
        .await
        .expect("move");
    assert!(Seed::holds_both(&next), "the files did not arrive");
    assert_eq!(seed.phase().await, Some(TorrentPhase::Seeding));
}

/// A client that goes away takes the handler with it, wherever that stands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_whose_caller_leaves_holds_nothing_back() {
    let seed = Seed::new().await;
    // The torrent leaves the session under this lock, so the start stands still there.
    let held = seed.service.inner.session.read().await;
    {
        let start = seed.service.start_relocation(seed.id, seed.to.clone());
        tokio::select! {
            _ = start => panic!("the start did not wait for the session"),
            () = is_out(&seed) => {}
        }
    }
    drop(held);

    works_again(&seed).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recheck_whose_caller_leaves_does_not_lose_the_seed() {
    let seed = Seed::new().await;
    // Adding the seed again reads the settings, so the recheck stands still before that.
    let held = seed.service.inner.settings.write().await;
    {
        let recheck = seed.service.recheck(seed.id);
        tokio::select! {
            _ = recheck => panic!("the recheck did not wait for the settings"),
            () = is_out(&seed) => {}
        }
    }
    drop(held);

    works_again(&seed).await;
}

/// A panic drops the move where it stands, as the test does: at its first step, with the journal
/// written and the package at the old folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_dropped_at_its_first_step_is_settled() {
    let seed = Seed::new().await;
    let relocation = seed
        .service
        .begin_relocation(seed.id, seed.to.clone())
        .await
        .expect("begin the move");

    let ended = seed.service.carry_out(relocation).now_or_never();

    assert!(ended.is_none(), "the move ended at once");
    works_again(&seed).await;
}

/// The same after the files have moved, before the seed is added again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_dropped_at_its_last_step_is_settled() {
    let seed = Seed::new().await;
    let relocation = seed
        .service
        .begin_relocation(seed.id, seed.to.clone())
        .await
        .expect("begin the move");
    let held = seed.service.inner.settings.write().await;
    let carried =
        tokio::time::timeout(Duration::from_secs(2), seed.service.carry_out(relocation)).await;
    drop(held);

    assert!(carried.is_err(), "the move did not wait for the settings");
    works_again(&seed).await;
}

/// The move stands still with its files at the new place and the package still at the old one. A
/// torrent added again now would create its files anew in the folder that was just emptied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recheck_during_a_move_is_refused_and_every_file_arrives() {
    let seed = Seed::new().await;
    let relocation = seed
        .service
        .begin_relocation(seed.id, seed.to.clone())
        .await
        .expect("begin the move");
    place_all(&relocation).await.expect("place the files");

    let recheck = seed.service.recheck(seed.id).await;
    let phase = seed.phase().await;
    let made_anew = seed.from.join("a.bin").exists();
    let moved = seed.service.carry_out(relocation).await;

    assert!(!made_anew, "the recheck created a file in the old folder");
    moved.expect("the move ends");
    assert!(Seed::holds_both(&seed.to), "the files did not arrive");
    assert!(!seed.from.exists(), "something is left in the old folder");
    assert_eq!(seed.destination().await, seed.to);
    assert!(recheck.is_err(), "the recheck was not refused");
    assert_eq!(phase, None, "the torrent was added while its files moved");
    assert_eq!(seed.phase().await, Some(TorrentPhase::Seeding));

    assert!(seed.service.recheck(seed.id).await.expect("recheck"));
    recheck_reports(&seed).await;
    assert!(!seed.from.exists(), "the check went to the old folder");
}

/// The recheck stands still between taking the seed out and adding it again. A move that began
/// there would empty the folder the seed is about to be added from.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_during_a_recheck_is_refused_and_works_afterwards() {
    let seed = Seed::new().await;
    // Every add reads the settings, and taking a torrent out does not.
    let settings = Arc::clone(&seed.service.inner.settings);
    let held = settings.write().await;
    let (service, id) = (seed.service.clone(), seed.id);
    let recheck = tokio::spawn(async move { service.recheck(id).await });
    is_out(&seed).await;

    let begun = tokio::time::timeout(
        WITHIN,
        seed.service.begin_relocation(seed.id, seed.to.clone()),
    )
    .await
    .expect("the move answers while the recheck runs");
    drop(held);

    assert!(begun.is_err(), "the move began during the recheck");
    assert!(recheck.await.expect("task").expect("recheck"));
    assert!(Seed::holds_both(&seed.from), "a file left the folder");
    assert_eq!(seed.phase().await, Some(TorrentPhase::Seeding));

    // Asked again it moves, also while the pieces are still being hashed, and the check that was
    // asked for still reports.
    seed.service
        .relocate(seed.id, seed.to.clone())
        .await
        .expect("move");
    assert!(Seed::holds_both(&seed.to), "the files did not arrive");
    assert!(!seed.from.exists(), "something is left in the old folder");
    recheck_reports(&seed).await;
}

/// The supervisor's passes and the start take a seed up on their own; none does during a move.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_seed_is_not_taken_up_while_its_files_move() {
    let seed = Seed::new().await;
    let relocation = seed
        .service
        .begin_relocation(seed.id, seed.to.clone())
        .await
        .expect("begin the move");
    place_all(&relocation).await.expect("place the files");

    seed.service.take_up_seed(seed.id).await.expect("pass");
    seed.service.recover().await.expect("recover");
    let phase = seed.phase().await;
    seed.service
        .carry_out(relocation)
        .await
        .expect("the move ends");

    assert_eq!(phase, None, "the seed was added while its files moved");
    assert!(Seed::holds_both(&seed.to), "the files did not arrive");
    assert!(!seed.from.exists(), "something is left in the old folder");
    assert_eq!(seed.phase().await, Some(TorrentPhase::Seeding));
}

/// A move that stopped half way is settled before the torrent is added: its files are in the new
/// folder, and the package names the old one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_left_half_way_is_settled_before_the_seed_is_taken_up() {
    let seed = Seed::new().await;
    let relocation = seed
        .service
        .begin_relocation(seed.id, seed.to.clone())
        .await
        .expect("begin the move");
    place_all(&relocation).await.expect("place the files");
    seed.service.inner.gates.end_relocation(seed.id);

    seed.service.take_up_seed(seed.id).await.expect("take up");

    assert!(Seed::holds_both(&seed.from), "the files did not come back");
    assert!(!seed.to.exists(), "something is left in the new folder");
    let state = seed.service.job_state(seed.id).await;
    assert!(state.relocation.is_none(), "the journal was not cleared");
    assert_eq!(seed.phase().await, Some(TorrentPhase::Seeding));
}

/// The row may have changed since the request was let through, so the move looks again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_row_that_neither_seeds_nor_is_paused_is_not_moved() {
    let seed = Seed::new().await;
    seed.database
        .transition_download(seed.id, DownloadState::Completed)
        .await
        .expect("leave seeding");

    let moved = seed.service.relocate(seed.id, seed.to.clone()).await;

    assert!(moved.is_err(), "the row was moved");
    assert!(Seed::holds_both(&seed.from), "a file left the folder");
    assert_eq!(seed.destination().await, seed.from);
}

/// The queue reads the package before the run asks whether a move is under way. A move that ended
/// in between has emptied the folder the run was told.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_told_the_former_folder_goes_on_in_the_new_one() {
    let swarm = Swarm::new().await;
    swarm.seed().await;
    let data = swarm.service.inner.data_dir.clone();
    let (from, to) = (
        data.join("downloads").join("swarm"),
        data.join("archive").join("swarm"),
    );
    swarm
        .service
        .relocate(swarm.id, to.clone())
        .await
        .expect("move");
    assert!(!from.exists(), "the old folder is not empty");
    swarm.service.forget(swarm.id).await;

    swarm.run().await.finish().await;

    assert!(!from.exists(), "the run wrote into the former folder");
    assert!(to.join("swarm.bin").exists(), "the file is gone");
}
