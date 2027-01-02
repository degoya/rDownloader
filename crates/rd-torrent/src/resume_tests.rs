//! A torrent that stands still in the engine runs again when its row does (RD-1620-10): after a
//! pause, after an orderly restart, and after a rebuild of the engine. Every case transfers a
//! real torrent through the runner, from a seeder on loopback.

use std::sync::atomic::Ordering;

use rd_scheduler::RunOutcome;

use crate::{
    registry::TorrentPhase,
    test_swarm::{HALFWAY, PAYLOAD_BYTES, Swarm},
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_torrent_runs_again_when_it_is_resumed() {
    let swarm = Swarm::new().await;
    let run = swarm.run().await;
    swarm.reach(HALFWAY).await;
    run.stop().await;
    assert!(!swarm.is_live().await, "the pause did not take");
    assert!(swarm.announces.load(Ordering::SeqCst) > 0);

    let outcome = swarm.run().await.finish().await;
    assert!(
        matches!(outcome, RunOutcome::Completed { .. }),
        "{outcome:?}"
    );
    swarm.assert_payload();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_torrent_runs_again_after_an_orderly_restart() {
    let mut swarm = Swarm::new().await;
    let run = swarm.run().await;
    swarm.reach(HALFWAY).await;
    // An orderly stop ends the runs first, then the process.
    run.stop().await;
    swarm.restart().await;

    let outcome = swarm.run().await.finish().await;
    assert!(
        matches!(outcome, RunOutcome::Completed { .. }),
        "{outcome:?}"
    );
    swarm.assert_payload();
}

/// The engine writes its list of verified pieces every 16 MiB, more than this torrent has; the
/// orderly stop writes it in time (RD-1780-02).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_orderly_stop_keeps_what_was_verified() {
    let swarm = Swarm::new().await;
    let run = swarm.run().await;
    swarm.reach(HALFWAY).await;
    run.stop().await;
    swarm.service.keep_progress().await;

    let handle = swarm.handle().await.expect("the torrent");
    let session = swarm.service.session().await.expect("session");
    let verified = crate::resume::verified_pieces(&session, &handle).expect("the pieces");
    assert!(verified.iter().any(|byte| *byte != 0), "nothing was loaded");
    let list = swarm
        .service
        .session_directory()
        .join(format!("{}.bitv", handle.info_hash().as_string()));
    assert_eq!(std::fs::read(&list).expect("the list"), verified);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_seed_the_session_kept_paused_uploads_again_after_a_restart() {
    let mut swarm = Swarm::new().await;
    swarm.seed().await;
    assert!(swarm.is_live().await, "the finished torrent does not seed");
    let handle = swarm.handle().await.expect("the seed");
    let session = swarm.service.session().await.expect("session");
    session.pause(&handle).await.expect("pause");
    drop((handle, session));

    swarm.restart().await;
    swarm.service.recover().await.expect("recover");
    swarm.become_live().await;
}

/// The check of a small torrent is over before anybody looks again, and it ends paused when it
/// began so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_seed_whose_check_is_over_already_is_started_all_the_same() {
    let swarm = Swarm::new().await;
    swarm.seed().await;
    let handle = swarm.handle().await.expect("the seed");
    let session = swarm.service.session().await.expect("session");
    session.pause(&handle).await.expect("pause");
    assert!(!swarm.is_live().await);
    swarm.service.start_after_check(swarm.id, session, handle);
    swarm.become_live().await;
}

/// A change only a new engine takes. The run goes on in it, from where it was.
async fn rebuild_keeps_the_run(swarm: &Swarm, rebuilds: bool) {
    let run = swarm.run().await;
    let before = swarm.reach(HALFWAY).await;
    let generation = swarm.service.session_generation().await;
    assert_eq!(swarm.service.reconfigure().await.is_ok(), rebuilds);
    assert!(
        swarm.service.session_generation().await > generation,
        "the engine was not replaced"
    );

    let mut lowest = u64::MAX;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    while !run.is_finished() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the torrent stands still after the rebuild"
        );
        lowest = lowest.min(swarm.committed().await);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let outcome = run.finish().await;
    assert!(
        matches!(outcome, RunOutcome::Completed { .. }),
        "{outcome:?}"
    );
    assert!(
        lowest >= before,
        "the rebuild lost verified data: {before} bytes before it, {lowest} after"
    );
    assert_eq!(swarm.committed().await, PAYLOAD_BYTES as u64);
    assert!(swarm.row().await.last_error.is_none());
    swarm.assert_payload();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_torrent_goes_on_in_the_rebuilt_engine() {
    let swarm = Swarm::new().await;
    swarm.service.session().await.expect("first session");
    swarm.settings.write().await.torrent_peer_limit = Some(20);
    rebuild_keeps_the_run(&swarm, true).await;
}

/// The engine cannot start with the new settings and is brought back with the previous ones: a
/// new engine all the same, and the run goes on in it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_torrent_goes_on_when_the_previous_engine_is_brought_back() {
    let swarm = Swarm::new().await;
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free port")
        .port();
    swarm.settings.write().await.torrent_listen_port = Some(port);
    swarm.service.session().await.expect("first session");
    let missing = url::Url::from_file_path(std::env::temp_dir().join("rd-torrent-no-blocklist"))
        .expect("file URL");
    swarm.settings.write().await.torrent_ip_blocklist_url = Some(missing.to_string());
    rebuild_keeps_the_run(&swarm, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_seed_goes_on_in_the_rebuilt_engine() {
    let swarm = Swarm::new().await;
    swarm.seed().await;
    swarm.settings.write().await.torrent_peer_limit = Some(20);
    swarm.service.reconfigure().await.expect("rebuild");
    swarm.become_live().await;
    let registry = swarm.service.inner.registry.read().await;
    let entry = registry.get(swarm.id).expect("supervised again");
    assert_eq!(entry.phase, TorrentPhase::Seeding);
    assert_eq!(entry.generation, swarm.service.session_generation().await);
}

/// Lets the kill switch find its interface gone, as a dropped tunnel does.
async fn lose_the_interface(swarm: &Swarm) {
    {
        let mut settings = swarm.settings.write().await;
        settings.torrent_bind_interface = Some("rd-nonexistent-interface".to_owned());
        settings.torrent_kill_switch_enabled = true;
    }
    swarm.service.engage_kill_switch().await;
}

async fn regain_the_interface(swarm: &Swarm) {
    swarm.settings.write().await.torrent_bind_interface = None;
    swarm.service.release_kill_switch().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resume_waits_for_the_kill_switch_and_its_release_starts_the_torrent() {
    let swarm = Swarm::new().await;
    let run = swarm.run().await;
    swarm.reach(HALFWAY).await;
    run.stop().await;

    lose_the_interface(&swarm).await;
    let run = swarm.run().await;
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert!(!swarm.is_live().await, "the resume went past the switch");
    assert!(!run.is_finished());

    regain_the_interface(&swarm).await;
    let outcome = run.finish().await;
    assert!(
        matches!(outcome, RunOutcome::Completed { .. }),
        "{outcome:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_kill_switch_does_not_start_a_torrent_paused_meanwhile() {
    let swarm = Swarm::new().await;
    let run = swarm.run().await;
    swarm.reach(HALFWAY).await;
    lose_the_interface(&swarm).await;
    assert!(!swarm.is_live().await, "the switch did not hold it");
    run.stop().await;

    regain_the_interface(&swarm).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert!(!swarm.is_live().await, "a paused torrent was started");
}
