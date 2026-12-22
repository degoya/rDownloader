//! Which trackers are left out, at every way into the engine (RD-1620-15).

use std::{collections::HashSet, io, net::IpAddr, sync::atomic::Ordering, time::Duration};

use librqbit::AddTorrent;
use rd_core::TrackerBlock;
use rd_http::{HostLookup, LookupFuture};
use rd_scheduler::RunOutcome;

use super::local_among;
use crate::{
    announce_list,
    test_swarm::{HALFWAY, Swarm},
};

/// Names with a fixed answer; every other one has none.
struct Names;

impl HostLookup for Names {
    fn lookup<'a>(&'a self, host: &'a str) -> LookupFuture<'a> {
        Box::pin(async move {
            let answer: &[&str] = match host {
                "public.example" => &["93.184.215.14"],
                "home.example" => &["192.168.1.10"],
                "both.example" => &["93.184.215.14", "10.0.0.2"],
                "slow.example" => {
                    tokio::time::sleep(Duration::from_secs(3600)).await;
                    &["10.0.0.2"]
                }
                // A URL that is not http has its address read as a name.
                "127.0.0.1" => &["127.0.0.1"],
                _ => return Err(io::Error::from(io::ErrorKind::NotFound)),
            };
            Ok(answer
                .iter()
                .map(|address| address.parse::<IpAddr>().expect("address"))
                .collect())
        })
    }
}

async fn judged(urls: &[&str]) -> HashSet<String> {
    local_among(&Names, urls.iter().map(|url| (*url).to_owned())).await
}

#[tokio::test]
async fn trackers_on_the_own_network_are_recognised() {
    let local = [
        "http://127.0.0.1:8710/announce",
        "udp://127.0.0.1:6969/announce",
        "http://[::1]/announce",
        "http://[::ffff:10.0.0.2]/announce",
        "https://192.168.1.10/announce",
        "http://172.16.0.1/announce",
        "http://169.254.1.1/announce",
        "http://100.64.0.1/announce",
        "udp://[fd00::2]:6969/announce",
        "udp://[fe80::1]:6969/announce",
        "http://localhost/announce",
        "http://nas:6969/announce",
        "udp://nas.local:6969/announce",
        "http://home.example/announce",
        "udp://home.example:6969/announce",
        "http://both.example/announce",
    ];
    let found = judged(&local).await;
    for url in local {
        assert!(found.contains(url), "{url} was not recognised");
    }
}

#[tokio::test]
async fn public_trackers_and_names_without_an_answer_stay() {
    let found = judged(&[
        "http://1.1.1.1/announce",
        "udp://[2606:4700:4700::1111]:6969/announce",
        "http://public.example/announce",
        "udp://unknown.example:6969/announce",
        "not a url",
    ])
    .await;
    assert!(found.is_empty(), "{found:?}");
}

/// Waits out the real [`super::LOOKUP_DEADLINE`]: the workspace builds tokio without its clock for tests.
#[tokio::test]
async fn a_name_without_an_answer_in_time_does_not_hold_up_the_others() {
    let found = judged(&[
        "http://slow.example/announce",
        "http://home.example/announce",
    ])
    .await;
    assert_eq!(
        found,
        HashSet::from(["http://home.example/announce".to_owned()])
    );
}

#[tokio::test]
async fn a_magnet_reaches_the_engine_without_blocked_trackers() {
    let swarm = Swarm::new().await;
    let magnet = "magnet:?xt=urn:btih:5bc6b46b9d9bab54fba6c9dc7aae44f0f46c4949\
                  &tr=http%3A%2F%2F127.0.0.1%2Fannounce&tr=http%3A%2F%2F1.1.1.1%2Fannounce";
    let extra = || Some(vec!["udp://10.0.0.2:6969/announce".to_owned()]);
    let ask = || {
        swarm
            .service
            .permitted(AddTorrent::from_url(magnet), extra())
    };

    let (AddTorrent::Url(allowed), trackers) = ask().await.expect("permitted") else {
        panic!("not a magnet any more");
    };
    assert_eq!((allowed.as_ref(), trackers), (magnet, extra()));

    swarm.settings.write().await.torrent_local_trackers_allowed = false;
    let (AddTorrent::Url(edited), trackers) = ask().await.expect("permitted") else {
        panic!("not a magnet any more");
    };
    assert_eq!(
        edited,
        "magnet:?xt=urn:btih:5bc6b46b9d9bab54fba6c9dc7aae44f0f46c4949\
         &tr=http%3A%2F%2F1.1.1.1%2Fannounce"
    );
    assert_eq!(trackers, Some(Vec::new()));
}

async fn noted(swarm: &Swarm) -> Vec<Option<TrackerBlock>> {
    let state = swarm.service.job_state(swarm.id).await;
    let metadata = state.metadata.expect("metadata");
    metadata
        .trackers
        .iter()
        .map(|entry| entry.blocked)
        .collect()
}

/// Every tracker the session's stored `.torrent` files name.
fn stored_trackers(swarm: &Swarm) -> Vec<String> {
    std::fs::read_dir(swarm.service.session_directory())
        .expect("session folder")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|name| name == "torrent"))
        .flat_map(|path| announce_list::tiers(&std::fs::read(path).expect("torrent")))
        .flatten()
        .flatten()
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_tracker_is_asked_once_it_is_allowed() {
    let swarm = Swarm::new().await;
    swarm.settings.write().await.torrent_local_trackers_allowed = false;
    let run = swarm.run().await;
    swarm.become_live().await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(swarm.announces.load(Ordering::SeqCst), 0);
    assert_eq!(noted(&swarm).await, [Some(TrackerBlock::LocalNetwork)]);
    assert_eq!(stored_trackers(&swarm), Vec::<String>::new());

    swarm.settings.write().await.torrent_local_trackers_allowed = true;
    swarm.service.reconfigure().await.expect("reconfigure");
    let outcome = run.finish().await;
    assert!(
        matches!(outcome, RunOutcome::Completed { .. }),
        "{outcome:?}"
    );
    assert!(swarm.announces.load(Ordering::SeqCst) > 0);
    assert_eq!(noted(&swarm).await, [None]);
    swarm.assert_payload();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restored_torrent_leaves_its_local_tracker_out() {
    let mut swarm = Swarm::new().await;
    let run = swarm.run().await;
    swarm.reach(HALFWAY).await;
    run.stop().await;
    assert_eq!(stored_trackers(&swarm).len(), 1);

    swarm.settings.write().await.torrent_local_trackers_allowed = false;
    swarm.restart().await;
    let before = swarm.announces.load(Ordering::SeqCst);
    let run = swarm.run().await;
    swarm.become_live().await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(swarm.announces.load(Ordering::SeqCst), before);
    assert_eq!(noted(&swarm).await, [Some(TrackerBlock::LocalNetwork)]);
    assert_eq!(stored_trackers(&swarm), Vec::<String>::new());
    run.stop().await;
}
