//! A changed tracker list reaches the engine (RD-1630-06): what was removed is asked no more,
//! what was added is asked, whatever the torrent was doing when the list changed. Every case
//! runs a real torrent between trackers on loopback that count their announces.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use rd_core::{ByteCount, TrackerBlock};
use rd_scheduler::RunOutcome;

use crate::test_swarm::{HALFWAY, Swarm};

/// Long enough for a whole transfer to take a minute, so that no case runs out of torrent.
const SLOW_BYTES_PER_SECOND: u64 = 64 * 1024;

/// Longer than the shortest interval between two announces to one tracker, five seconds.
const LONGER_THAN_AN_INTERVAL: Duration = Duration::from_secs(7);

async fn slow_swarm() -> Swarm {
    let swarm = Swarm::new().await;
    swarm
        .settings
        .write()
        .await
        .torrent_download_limit_bytes_per_second = ByteCount::new(SLOW_BYTES_PER_SECOND).ok();
    swarm
}

/// Waits until the row lists the tracker its torrent names, which it learns while it runs.
async fn list_is_known(swarm: &Swarm) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while swarm.listed_trackers().await.is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the row does not list the torrent's tracker"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn is_asked(announces: &AtomicUsize) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while announces.load(Ordering::SeqCst) == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the added tracker is not asked"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The torrent's own tracker is not asked for longer than its interval.
async fn own_tracker_stays_silent(swarm: &Swarm, before: usize) {
    tokio::time::sleep(LONGER_THAN_AN_INTERVAL).await;
    assert_eq!(
        swarm.announces.load(Ordering::SeqCst),
        before,
        "the removed tracker is still asked"
    );
}

/// A torrent that ran, was paused, and has `urls` as its trackers now.
async fn paused_with(swarm: &Swarm, urls: &[&str]) {
    let run = swarm.run().await;
    swarm.become_live().await;
    list_is_known(swarm).await;
    run.stop().await;
    swarm.set_trackers(urls).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_torrent_uses_the_changed_trackers_when_it_is_resumed() {
    let swarm = Swarm::new().await;
    let (added, asked) = swarm.another_tracker().await;
    let run = swarm.run().await;
    swarm.reach(HALFWAY).await;
    run.stop().await;
    swarm.set_trackers(&[&added]).await;
    let before = swarm.announces.load(Ordering::SeqCst);

    let run = swarm.run().await;
    is_asked(&asked).await;
    let outcome = run.finish().await;
    assert!(
        matches!(outcome, RunOutcome::Completed { .. }),
        "{outcome:?}"
    );
    swarm.assert_payload();
    assert_eq!(
        swarm.announces.load(Ordering::SeqCst),
        before,
        "the removed tracker is still asked"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removed_tracker_stays_removed_after_a_restart() {
    let mut swarm = slow_swarm().await;
    let (added, asked) = swarm.another_tracker().await;
    paused_with(&swarm, &[&added]).await;
    swarm.restart().await;
    let before = swarm.announces.load(Ordering::SeqCst);

    let run = swarm.run().await;
    is_asked(&asked).await;
    own_tracker_stays_silent(&swarm, before).await;
    assert_eq!(swarm.listed_trackers().await, [added]);
    run.stop().await;
}

/// An empty list is a choice too: the torrent's own trackers do not come back into it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_torrent_whose_trackers_were_all_removed_asks_none() {
    let mut swarm = slow_swarm().await;
    paused_with(&swarm, &[]).await;
    let before = swarm.announces.load(Ordering::SeqCst);

    let run = swarm.run().await;
    swarm.become_live().await;
    own_tracker_stays_silent(&swarm, before).await;
    assert!(swarm.listed_trackers().await.is_empty());
    run.stop().await;

    swarm.restart().await;
    let run = swarm.run().await;
    swarm.become_live().await;
    own_tracker_stays_silent(&swarm, before).await;
    assert!(swarm.listed_trackers().await.is_empty());
    run.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_torrent_follows_the_changed_trackers() {
    let swarm = slow_swarm().await;
    let (added, asked) = swarm.another_tracker().await;
    let run = swarm.run().await;
    swarm.become_live().await;
    list_is_known(&swarm).await;

    swarm.set_trackers(&[&added]).await;
    is_asked(&asked).await;
    let before = swarm.announces.load(Ordering::SeqCst);
    own_tracker_stays_silent(&swarm, before).await;
    assert!(!run.is_finished(), "the change ended the download");
    run.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_seed_follows_the_changed_trackers() {
    let swarm = Swarm::new().await;
    let (added, asked) = swarm.another_tracker().await;
    swarm.seed().await;
    list_is_known(&swarm).await;

    swarm.set_trackers(&[&added]).await;
    swarm.service.nudge_seeding();
    is_asked(&asked).await;
    let before = swarm.announces.load(Ordering::SeqCst);
    own_tracker_stays_silent(&swarm, before).await;
    assert_eq!(
        swarm.row().await.state,
        rd_core::DownloadState::Seeding,
        "the change ended the seed"
    );
}

/// The rule for the own network (RD-1620-15) holds for a changed list as for any other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_list_keeps_to_the_rule_for_the_own_network() {
    let swarm = slow_swarm().await;
    let (added, asked): (String, Arc<AtomicUsize>) = swarm.another_tracker().await;
    paused_with(&swarm, &[&added]).await;
    swarm.settings.write().await.torrent_local_trackers_allowed = false;
    let before = swarm.announces.load(Ordering::SeqCst);

    let run = swarm.run().await;
    swarm.become_live().await;
    own_tracker_stays_silent(&swarm, before).await;
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    let metadata = swarm.service.job_state(swarm.id).await.metadata;
    let noted: Vec<_> = metadata
        .into_iter()
        .flat_map(|metadata| metadata.trackers)
        .map(|tracker| tracker.blocked)
        .collect();
    assert_eq!(noted, [Some(TrackerBlock::LocalNetwork)]);
    run.stop().await;
}

/// Changes the seed's list while the engine cannot write its own, so that the seed leaves the
/// session and the add after it fails, and returns when it has. What stands in the way is gone
/// then.
async fn drop_the_seed(swarm: &Swarm, added: &str) {
    // The engine writes its list to this name first; a folder there refuses it, on every system.
    let session = crate::forget::session_folder(&swarm.service.inner.data_dir);
    let obstacle = session.join("session.json.tmp");
    std::fs::create_dir(&obstacle).expect("obstacle");
    swarm.set_trackers(&[added]).await;
    swarm.service.nudge_seeding();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        // The claim of the add is held until it has failed; a move is refused as long.
        let gates = &swarm.service.inner.gates;
        if swarm.handle().await.is_none() && gates.begin_relocation(swarm.id).is_ok() {
            gates.end_relocation(swarm.id);
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the seed did not leave the session"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    std::fs::remove_dir(&obstacle).expect("remove the obstacle");
    assert_eq!(
        swarm.row().await.state,
        rd_core::DownloadState::Seeding,
        "the failed change ended the seed"
    );
}

/// The torrent is out of the session when adding it again fails. Its row still says "seeding", so
/// the supervisor takes it up again, not only the next start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_seed_that_was_not_added_again_is_taken_up_at_the_next_pass() {
    let swarm = Swarm::new().await;
    let (added, asked) = swarm.another_tracker().await;
    swarm.seed().await;
    list_is_known(&swarm).await;
    drop_the_seed(&swarm, &added).await;

    swarm.service.nudge_seeding();
    swarm.become_live().await;
    is_asked(&asked).await;
    assert_eq!(swarm.row().await.state, rd_core::DownloadState::Seeding);
}

/// What the engine held is enough for that: a magnet would have to find a peer for its metadata
/// first, and a stored `.torrent` may be gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_seed_that_was_not_added_again_does_not_need_its_source() {
    let swarm = Swarm::new().await;
    let (added, asked) = swarm.another_tracker().await;
    swarm.seed().await;
    list_is_known(&swarm).await;
    let source = swarm
        .row()
        .await
        .source
        .to_file_path()
        .expect("stored file");
    std::fs::remove_file(source).expect("remove the stored file");
    drop_the_seed(&swarm, &added).await;

    swarm.service.nudge_seeding();
    swarm.become_live().await;
    is_asked(&asked).await;
}
