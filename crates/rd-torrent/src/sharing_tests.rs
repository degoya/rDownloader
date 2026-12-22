//! Sharing switched off means that no byte leaves, not even while the torrent downloads
//! (RD-1620-25). Asked of the wire: a second peer on loopback that knows nobody but this
//! service and takes whatever it hands out.

use std::{path::PathBuf, sync::Arc, time::Duration};

use rd_core::DownloadId;

use crate::test_swarm::{HALFWAY, Swarm};

/// How long the other peer gets: many times what the first pieces take on loopback.
const ASKS_FOR: Duration = Duration::from_secs(4);

/// A peer whose only source is the service, in a folder of its own.
struct Asker {
    _session: Arc<librqbit::Session>,
    torrent: Arc<librqbit::ManagedTorrent>,
    folder: PathBuf,
}

impl Drop for Asker {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

impl Asker {
    async fn new(swarm: &Swarm) -> Self {
        let folder = std::env::temp_dir().join(format!("rd-torrent-asker-{}", DownloadId::new()));
        std::fs::create_dir_all(&folder).expect("asker folder");
        let port = swarm
            .service
            .session()
            .await
            .expect("session")
            .listen_addr()
            .expect("the service listens")
            .port();
        let session = librqbit::Session::new_with_opts(
            folder.clone(),
            librqbit::SessionOptions {
                dht: None,
                disable_trackers: true,
                disable_local_service_discovery: true,
                ..Default::default()
            },
        )
        .await
        .expect("asker session");
        let stored = swarm.row().await.source.to_file_path().expect("a file");
        let torrent = session
            .add_torrent(
                librqbit::AddTorrent::from_bytes(std::fs::read(stored).expect("torrent")),
                Some(librqbit::AddTorrentOptions {
                    initial_peers: Some(vec![(std::net::Ipv4Addr::LOCALHOST, port).into()]),
                    overwrite: true,
                    ..Default::default()
                }),
            )
            .await
            .expect("add")
            .into_handle()
            .expect("handle");
        torrent.wait_until_initialized().await.expect("checked");
        Self {
            _session: session,
            torrent,
            folder,
        }
    }

    /// The verified bytes it got within [`ASKS_FOR`]; returns at the first ones.
    async fn received(&self) -> u64 {
        let deadline = tokio::time::Instant::now() + ASKS_FOR;
        loop {
            let received = self.torrent.stats().progress_bytes;
            if received > 0 || tokio::time::Instant::now() >= deadline {
                return received;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

async fn handed_out_while_downloading(sharing: bool) -> u64 {
    let swarm = Swarm::new().await;
    swarm.settings.write().await.torrent_sharing_enabled = sharing;
    let run = swarm.run().await;
    swarm.reach(HALFWAY).await;
    let received = Asker::new(&swarm).await.received().await;
    assert!(
        !run.is_finished(),
        "the download ended first and proves nothing"
    );
    run.stop().await;
    received
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_is_uploaded_while_sharing_is_off() {
    assert_eq!(handed_out_while_downloading(false).await, 0);
}

/// The other half: the same peer does get data once sharing is on, so the zero above is the
/// switch and not a peer that never came through.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn data_is_uploaded_while_sharing_is_on() {
    assert!(handed_out_while_downloading(true).await > 0);
}
