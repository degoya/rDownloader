//! A stop during the search for a magnet's metadata (RD-1630-06).

use std::{sync::atomic::Ordering, time::Duration};

use crate::test_swarm::Swarm;

/// The swarm's tracker answers for every torrent, and its seeder has this one not: the search
/// goes on until somebody ends it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_ends_the_search_for_a_magnet_s_metadata() {
    let swarm = Swarm::new().await;
    let torrent = std::fs::read(
        swarm
            .row()
            .await
            .source
            .to_file_path()
            .expect("stored torrent"),
    )
    .expect("torrent");
    let tracker = crate::parse_torrent(&torrent)
        .expect("fixture")
        .metadata
        .trackers
        .remove(0)
        .url;
    let mut file = swarm.row().await;
    let mut magnet =
        url::Url::parse("magnet:?xt=urn:btih:5bc6b46b9d9bab54fba6c9dc7aae44f0f46c4949")
            .expect("magnet");
    magnet.query_pairs_mut().append_pair("tr", &tracker);
    file.source = magnet;

    let run = swarm.run_file(file);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while swarm.announces.load(Ordering::SeqCst) == 0 {
        assert!(!run.is_finished(), "the search ended by itself");
        assert!(
            tokio::time::Instant::now() < deadline,
            "the search did not begin"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    run.stop().await;

    let session = swarm.service.session().await.expect("session");
    assert_eq!(
        session.with_torrents(|torrents| torrents.count()),
        0,
        "the stopped search left a torrent behind"
    );
    // It asks nobody any more; an announce comes every five seconds while it does.
    let before = swarm.announces.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(7)).await;
    assert_eq!(swarm.announces.load(Ordering::SeqCst), before);
}
