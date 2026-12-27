//! RD-1700-01: torrents on a system with and without IPv6.

use std::{path::PathBuf, sync::atomic::Ordering};

use librqbit::{ListenerOptions, SessionOptions};

use super::{Ipv6Probe, settle};
use crate::TorrentService;

/// A directory below the system temp dir, removed again when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("rd-torrent-family-{}", rd_core::DownloadId::new()));
        std::fs::create_dir_all(&path).expect("scratch dir");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn service(scratch: &Scratch, probe: Ipv6Probe) -> TorrentService {
    let database = rd_db::Database::open(scratch.0.join("torrent.sqlite3"))
        .await
        .expect("database");
    let settings = crate::shared_settings(&database).await.expect("settings");
    TorrentService::builder(
        database,
        settings,
        scratch.0.clone(),
        scratch.0.join("downloads"),
    )
    .with_ipv6_probe(probe)
    .start()
}

#[tokio::test]
async fn with_ipv6_the_session_is_built_as_ever() {
    let scratch = Scratch::new();
    let service = service(&scratch, || true).await;
    let (mut options, mut listen) = (SessionOptions::default(), ListenerOptions::default());
    settle(&service.inner, &mut options, &mut listen);
    service.shutdown();
    assert!(!options.ipv4_only);
    assert!(!options.disable_local_service_discovery);
    assert!(!listen.ipv4_only);
    assert!(listen.listen_addr.is_ipv6());
    assert!(!service.inner.ipv6_missing_logged.load(Ordering::SeqCst));
}

#[tokio::test]
async fn without_ipv6_the_session_keeps_to_ipv4_and_the_log_says_so_once() {
    let scratch = Scratch::new();
    let service = service(&scratch, || false).await;
    for _ in 0..2 {
        let (mut options, mut listen) = (SessionOptions::default(), ListenerOptions::default());
        settle(&service.inner, &mut options, &mut listen);
        assert!(options.ipv4_only);
        assert!(options.disable_local_service_discovery);
        assert!(listen.ipv4_only);
        assert!(service.inner.ipv6_missing_logged.load(Ordering::SeqCst));
    }
    service.shutdown();
}

/// The tests in `on_such_a_system`, run again by a process that cannot create an IPv6 socket.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn torrents_run_on_a_system_without_ipv6() {
    let output = tokio::process::Command::new("python3")
        .args(["-c", include_str!("without_ipv6.py")])
        .arg(std::env::current_exe().expect("this test program"))
        .args(["ip_family::tests::on_such_a_system::", "--ignored"])
        .output()
        .await
        .expect("python3 runs");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{said}");
    assert!(said.contains("3 passed"), "{said}");
}

#[cfg(target_os = "linux")]
mod on_such_a_system {
    use librqbit::{DhtSessionConfig, ListenerMode, Session, dht::DhtPersistenceConfig};
    use rd_scheduler::RunOutcome;

    use super::*;
    use crate::{ip_family::ipv6_available, test_swarm::Swarm};

    /// A session as the service builds one, with a DHT that knows no other node.
    async fn session(
        scratch: &Scratch,
        mode: ListenerMode,
        port: u16,
    ) -> anyhow::Result<std::sync::Arc<Session>> {
        let service = service(scratch, ipv6_available).await;
        let mut options = SessionOptions {
            dht: Some(DhtSessionConfig {
                bootstrap_addrs: Some(Vec::new()),
                persistence: Some(DhtPersistenceConfig {
                    config_filename: Some(scratch.0.join("dht.json")),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut listen = ListenerOptions {
            mode,
            ..Default::default()
        };
        listen.listen_addr.set_port(port);
        settle(&service.inner, &mut options, &mut listen);
        service.shutdown();
        options.listen = Some(listen);
        Session::new_with_opts(scratch.0.join("downloads"), options).await
    }

    #[tokio::test]
    #[ignore = "started by torrents_run_on_a_system_without_ipv6"]
    async fn the_session_starts_in_every_listen_mode() {
        assert!(!ipv6_available());
        for mode in [
            ListenerMode::TcpOnly,
            ListenerMode::UtpOnly,
            ListenerMode::TcpAndUtp,
        ] {
            let scratch = Scratch::new();
            let session = session(&scratch, mode, 0).await.expect("session");
            let address = session.listen_addr().expect("listener");
            assert!(address.is_ipv4(), "{mode:?}: {address}");
            assert!(
                session
                    .get_dht()
                    .is_some_and(|dht| dht.listen_addr().is_ipv4())
            );
            session.stop().await;
        }
    }

    #[tokio::test]
    #[ignore = "started by torrents_run_on_a_system_without_ipv6"]
    async fn a_port_in_use_is_still_reported_as_that() {
        let other = std::net::TcpListener::bind("0.0.0.0:0").expect("another program's socket");
        let port = other.local_addr().expect("address").port();
        let scratch = Scratch::new();
        let Err(refused) = session(&scratch, ListenerMode::TcpOnly, port).await else {
            panic!("the session listens on a port another program holds");
        };
        let kind = refused
            .chain()
            .find_map(|cause| cause.downcast_ref::<std::io::Error>())
            .map(std::io::Error::kind);
        let said = format!("{refused:#}");
        assert!(
            kind == Some(std::io::ErrorKind::AddrInUse) || said.contains("os error 98"),
            "{said}"
        );
    }

    #[tokio::test]
    #[ignore = "started by torrents_run_on_a_system_without_ipv6"]
    async fn a_torrent_found_through_a_udp_tracker_downloads() {
        let swarm = Swarm::new().await;
        let (tracker, asked) = swarm.udp_tracker().await;
        // The row knows its trackers once the torrent has been read, so it runs for a moment first.
        let run = swarm.run().await;
        swarm.reach(1).await;
        run.stop().await;
        swarm.set_trackers(&[tracker.as_str()]).await;
        let before = swarm.announces.load(Ordering::SeqCst);
        let outcome = swarm.run().await.finish().await;
        assert!(
            matches!(
                outcome,
                RunOutcome::Completed { .. } | RunOutcome::Detached { .. }
            ),
            "{outcome:?}"
        );
        assert!(asked.load(Ordering::SeqCst) > 0, "the UDP tracker is asked");
        assert_eq!(
            swarm.announces.load(Ordering::SeqCst),
            before,
            "the seeder was found through the UDP tracker alone"
        );
        swarm.assert_payload();
    }
}
