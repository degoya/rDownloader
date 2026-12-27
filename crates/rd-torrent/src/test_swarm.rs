//! A swarm of one seeder and one tracker, both on loopback, for the tests that need a torrent
//! which really transfers (RD-1620-10): the real engine on both sides, the service's own runner
//! on the downloading one. No DHT, no local discovery, no address beyond `127.0.0.1`.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use rd_core::{ByteCount, DownloadFile, DownloadId, DownloadKind, DownloadPackage, DownloadState};
use rd_scheduler::{ExternalRunner, RunOutcome};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

use crate::{SharedTorrentSettings, TorrentRunner, TorrentService};

/// Size of the torrent's one file.
pub(crate) const PAYLOAD_BYTES: usize = 4 * 1024 * 1024;

/// How fast the downloading side may go: slow enough to be stopped in the middle, fast enough
/// that a whole transfer takes some eight seconds.
const DOWNLOAD_BYTES_PER_SECOND: u64 = 512 * 1024;

/// Verified bytes after which a test acts on the running transfer.
pub(crate) const HALFWAY: u64 = 1024 * 1024;

/// Longest a transfer may take before a test counts it as standing still.
const FINISH_WITHIN: Duration = Duration::from_secs(60);

const NAME: &str = "swarm.bin";

/// A directory below the system temp dir, removed again when the test ends.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Bytes that differ from piece to piece.
fn payload() -> Vec<u8> {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut bytes = Vec::with_capacity(PAYLOAD_BYTES);
    while bytes.len() < PAYLOAD_BYTES {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        bytes.extend_from_slice(&state.to_le_bytes());
    }
    bytes
}

/// An HTTP tracker on loopback that names one peer, `peer`, and counts its announces.
async fn tracker(peer: u16) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let announces = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&announces);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let seen = Arc::clone(&seen);
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buffer = [0_u8; 1024];
                while !raw.windows(4).any(|window| window == b"\r\n\r\n") {
                    match stream.read(&mut buffer).await {
                        Ok(0) | Err(_) => return,
                        Ok(read) => raw.extend_from_slice(&buffer[..read]),
                    }
                }
                seen.fetch_add(1, Ordering::SeqCst);
                let mut body = b"d8:intervali2e5:peers6:".to_vec();
                body.extend_from_slice(&[127, 0, 0, 1]);
                body.extend_from_slice(&peer.to_be_bytes());
                body.push(b'e');
                let mut response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                )
                .into_bytes();
                response.extend_from_slice(&body);
                let _ = stream.write_all(&response).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    (format!("http://{address}/announce"), announces)
}

/// A UDP tracker (BEP 15) on loopback that names one peer, `peer`, and counts its announces.
#[cfg(target_os = "linux")]
async fn udp_tracker(peer: u16) -> (String, Arc<AtomicUsize>) {
    let socket = tokio::net::UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = socket.local_addr().expect("address");
    let announces = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&announces);
    tokio::spawn(async move {
        let mut request = [0_u8; 1024];
        while let Ok((read, from)) = socket.recv_from(&mut request).await {
            if read < 16 {
                continue;
            }
            // Action and transaction id go back as they came.
            let mut answer = request[8..16].to_vec();
            if answer[..4] == [0, 0, 0, 0] {
                answer.extend_from_slice(&7_u64.to_be_bytes());
            } else {
                seen.fetch_add(1, Ordering::SeqCst);
                // Interval, leechers, seeders, one peer.
                for number in [1800_u32, 0, 1] {
                    answer.extend_from_slice(&number.to_be_bytes());
                }
                answer.extend_from_slice(&[127, 0, 0, 1]);
                answer.extend_from_slice(&peer.to_be_bytes());
            }
            let _ = socket.send_to(&answer, from).await;
        }
    });
    (format!("udp://{address}/announce"), announces)
}

/// The seeder, the tracker, and one queue row that downloads the torrent.
pub(crate) struct Swarm {
    /// Seeds for as long as the swarm lives.
    seeder: Arc<librqbit::Session>,
    /// Announces the tracker has answered.
    pub(crate) announces: Arc<AtomicUsize>,
    pub(crate) database: rd_db::Database,
    pub(crate) settings: SharedTorrentSettings,
    pub(crate) service: TorrentService,
    pub(crate) id: DownloadId,
    package: DownloadPackage,
    scratch: Scratch,
}

/// A run of the queue row, as the queue would start one.
pub(crate) struct Run {
    task: JoinHandle<RunOutcome>,
    stop: CancellationToken,
}

impl Run {
    /// Stops the run as a pause or an orderly shutdown does.
    pub(crate) async fn stop(self) {
        self.stop.cancel();
        let outcome = tokio::time::timeout(FINISH_WITHIN, self.task)
            .await
            .expect("the run ended after its stop")
            .expect("run");
        assert!(matches!(outcome, RunOutcome::Stopped), "{outcome:?}");
    }

    /// Waits for the run to end by itself.
    pub(crate) async fn finish(self) -> RunOutcome {
        tokio::time::timeout(FINISH_WITHIN, self.task)
            .await
            .expect("the torrent stands still: the run did not end")
            .expect("run")
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.task.is_finished()
    }
}

fn start_service(
    database: &rd_db::Database,
    settings: &SharedTorrentSettings,
    scratch: &Path,
) -> TorrentService {
    TorrentService::builder(
        database.clone(),
        Arc::clone(settings),
        scratch.to_path_buf(),
        scratch.join("downloads"),
    )
    .with_loopback_only()
    .start()
}

impl Swarm {
    pub(crate) async fn new() -> Self {
        let scratch =
            Scratch(std::env::temp_dir().join(format!("rd-torrent-swarm-{}", DownloadId::new())));
        let seeded = scratch.0.join("seeder");
        std::fs::create_dir_all(&seeded).expect("seeder folder");
        std::fs::write(seeded.join(NAME), payload()).expect("payload");
        let seeder = librqbit::Session::new_with_opts(
            seeded.clone(),
            librqbit::SessionOptions {
                dht: None,
                disable_trackers: true,
                disable_local_service_discovery: true,
                listen: Some(librqbit::ListenerOptions {
                    mode: librqbit::ListenerMode::TcpOnly,
                    listen_addr: (std::net::Ipv4Addr::LOCALHOST, 0).into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .await
        .expect("seeder session");
        let port = seeder.listen_addr().expect("seeder port").port();
        let (announce, announces) = tracker(port).await;
        let (created, seed) = seeder
            .create_and_serve_torrent(
                &seeded.join(NAME),
                librqbit::CreateTorrentOptions {
                    trackers: vec![announce.clone()],
                    piece_length: Some(64 * 1024),
                    ..Default::default()
                },
            )
            .await
            .unwrap_or_else(|_| panic!("the seeder did not take the torrent"));
        seed.wait_until_initialized().await.expect("seeder checked");
        let torrent = created.as_bytes().expect("torrent bytes");

        let database = rd_db::Database::open(scratch.0.join("torrent.sqlite3"))
            .await
            .expect("database");
        let settings = crate::shared_settings(&database).await.expect("settings");
        {
            let mut settings = settings.write().await;
            settings.torrent_download_limit_bytes_per_second =
                ByteCount::new(DOWNLOAD_BYTES_PER_SECOND).ok();
            // The swarm's tracker is on loopback.
            settings.torrent_local_trackers_allowed = true;
        }
        let service = start_service(&database, &settings, &scratch.0);
        let (_, stored) = service.store_torrent_file(&torrent).await.expect("store");
        let package = database
            .create_package(rd_db::NewPackage {
                id: rd_core::PackageId::new(),
                name: "swarm".to_owned(),
                destination: scratch
                    .0
                    .join("downloads")
                    .join("swarm")
                    .display()
                    .to_string(),
                category_id: None,
                priority: Some(rd_core::DownloadPriority::default()),
                postprocess_level: None,
                script: None,
                enrichment: Vec::new(),
            })
            .await
            .expect("package");
        let id = DownloadId::new();
        database
            .create_download(rd_db::NewDownload {
                id,
                package_id: package.id,
                source: url::Url::from_file_path(&stored).expect("file URL"),
                file_name: NAME.to_owned(),
                total_bytes: None,
                expected_checksum: None,
                account_id: None,
                proxy_profile_id: None,
                auth_profile: rd_core::AuthProfileSelection::Auto,
                initial_state: DownloadState::Queued,
                kind: DownloadKind::Torrent,
                media: None,
                remote_credential_id: None,
                replay: None,
                secret_fragment: None,
                mirror_group: None,
                enrichment: Vec::new(),
            })
            .await
            .expect("download");
        for state in [DownloadState::Resolving, DownloadState::Downloading] {
            database
                .transition_download(id, state)
                .await
                .expect("transition");
        }
        Self {
            seeder,
            announces,
            database,
            settings,
            service,
            id,
            package,
            scratch,
        }
    }

    pub(crate) async fn row(&self) -> DownloadFile {
        self.database
            .get_download(self.id)
            .await
            .expect("read the row")
            .expect("the row")
    }

    /// A second tracker that names the same seeder, and the announces it has answered.
    pub(crate) async fn another_tracker(&self) -> (String, Arc<AtomicUsize>) {
        tracker(self.seeder.listen_addr().expect("seeder port").port()).await
    }

    /// A tracker over UDP that names the same seeder, and the announces it has answered.
    #[cfg(target_os = "linux")]
    pub(crate) async fn udp_tracker(&self) -> (String, Arc<AtomicUsize>) {
        udp_tracker(self.seeder.listen_addr().expect("seeder port").port()).await
    }

    /// Replaces the row's tracker list, as the detail view's save does.
    pub(crate) async fn set_trackers(&self, urls: &[&str]) {
        let trackers = urls
            .iter()
            .map(|url| {
                rd_core::TorrentTracker::new((*url).to_owned(), 0, rd_core::TrackerOrigin::User)
            })
            .collect();
        self.service
            .update_job_state(self.id, move |state| state.set_trackers(trackers))
            .await
            .expect("store the trackers");
    }

    /// The trackers the row lists.
    pub(crate) async fn listed_trackers(&self) -> Vec<String> {
        let metadata = self.service.job_state(self.id).await.metadata;
        metadata
            .into_iter()
            .flat_map(|metadata| metadata.trackers)
            .map(|tracker| tracker.url)
            .collect()
    }

    /// Starts the row through the service's own runner.
    pub(crate) async fn run(&self) -> Run {
        self.run_file(self.row().await)
    }

    /// Starts `file` through the service's own runner.
    pub(crate) fn run_file(&self, file: DownloadFile) -> Run {
        let runner = TorrentRunner::new(self.service.clone());
        let package = self.package.clone();
        let stop = CancellationToken::new();
        let cancellation = stop.clone();
        let task = tokio::spawn(async move {
            let limits = rd_scheduler::RunLimits {
                max_parallel_requests: 1,
                bandwidth: rd_scheduler::BandwidthService::new().upload_limiter(),
                address_policy: None,
            };
            runner
                .run(&file, &package, cancellation, limits)
                .await
                .expect("the run answers with an outcome")
        });
        Run { task, stop }
    }

    /// The verified bytes the row shows.
    pub(crate) async fn committed(&self) -> u64 {
        self.row().await.committed_bytes.get()
    }

    /// Waits until the row shows at least `bytes`, and returns what it shows.
    pub(crate) async fn reach(&self, bytes: u64) -> u64 {
        let deadline = tokio::time::Instant::now() + FINISH_WITHIN;
        loop {
            let committed = self.committed().await;
            if committed >= bytes {
                return committed;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the torrent stands still at {committed} bytes"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The row's torrent in the running session, by the registry.
    pub(crate) async fn handle(&self) -> Option<Arc<librqbit::ManagedTorrent>> {
        let entry = self
            .service
            .inner
            .registry
            .read()
            .await
            .get(self.id)
            .cloned()?;
        self.service
            .session()
            .await
            .expect("session")
            .get(entry.handle())
    }

    /// Whether the row's torrent exchanges data in the running session.
    pub(crate) async fn is_live(&self) -> bool {
        self.handle()
            .await
            .is_some_and(|handle| handle.live().is_some())
    }

    /// Waits until the row's torrent is live in the running session.
    pub(crate) async fn become_live(&self) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !self.is_live().await {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the torrent was not started in the running session"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Runs the row to its end and leaves it seeding, as the queue does with a detached run.
    pub(crate) async fn seed(&self) {
        {
            let mut settings = self.settings.write().await;
            settings.torrent_sharing_enabled = true;
            settings.torrent_seeding_enabled = true;
            settings.torrent_seed_ratio = 0.0;
            settings.torrent_download_limit_bytes_per_second = None;
        }
        let outcome = self.run().await.finish().await;
        let RunOutcome::Detached { state } = outcome else {
            panic!("the torrent does not seed: {outcome:?}");
        };
        self.database
            .transition_download(self.id, state)
            .await
            .expect("transition");
    }

    /// Ends the service as an orderly stop does and starts a new one over the same data.
    pub(crate) async fn restart(&mut self) {
        self.service.shutdown();
        let slot = self.service.inner.session.write().await.take();
        if let Some(slot) = slot {
            slot.session.stop().await;
        }
        self.service = start_service(&self.database, &self.settings, &self.scratch.0);
    }

    /// The downloaded file is the seeded one, byte for byte.
    pub(crate) fn assert_payload(&self) {
        let written =
            std::fs::read(Path::new(&self.package.destination).join(NAME)).expect("the file");
        assert!(written == payload(), "the downloaded file differs");
    }
}
