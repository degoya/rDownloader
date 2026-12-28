//! The server and the transfer the replacement cases run with: a server that slows down single
//! connections, and rules that count in tenths of a second.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::Result;
use async_trait::async_trait;
use rd_core::{ChunkId, DownloadId};
use rd_limits::LimiterRegistry;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_util::sync::CancellationToken;

use crate::{
    CheckpointSink, ChunkSpec, ClientContext, ClientKey, ClientPool, DownloadEngine,
    DownloadOutcome, DownloadRequest, HttpDownloadError, PaceBook, PaceEventKind, PaceHoster,
    PaceRules, TransferClient,
};

pub(super) const SIZE: u64 = 3 * 1024 * 1024;
/// What a connection carries before it becomes slow.
pub(super) const FAST: u64 = 1024 * 1024;
const FAST_RATE: f64 = 2.0 * 1024.0 * 1024.0;
pub(super) const SLOW_RATE: f64 = 24.0 * 1024.0;

pub(super) fn payload() -> Vec<u8> {
    (0..SIZE)
        .map(|at| (at % 251) as u8 ^ (at / 65_536) as u8)
        .collect()
}

/// How the server treats its connections, counted from zero.
#[derive(Clone, Copy, Debug)]
pub(super) enum Manner {
    /// The first becomes slow, every later one stays fast.
    FirstSlows,
    /// Each one becomes slow after a third of the file.
    EachSlows,
    /// The first becomes slow, every later one is slow from the start.
    SlowForGood,
    /// The first sends nothing more, every later one is slow from the start.
    FallsSilent,
    /// The first becomes slow; the requests after it are answered with this status, that many
    /// times.
    Refuses(u16, usize),
}

pub(super) struct Server {
    pub(super) manner: Manner,
    pub(super) connections: AtomicUsize,
    pub(super) open: AtomicUsize,
    pub(super) most: AtomicUsize,
    pub(super) sent: AtomicU64,
    pub(super) refused: AtomicUsize,
    /// The first byte each request asked for.
    pub(super) asked: Mutex<Vec<u64>>,
}

impl Server {
    async fn start(manner: Manner) -> (Arc<Self>, url::Url) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("address");
        let server = Arc::new(Self {
            manner,
            connections: AtomicUsize::new(0),
            open: AtomicUsize::new(0),
            most: AtomicUsize::new(0),
            sent: AtomicU64::new(0),
            refused: AtomicUsize::new(0),
            asked: Mutex::default(),
        });
        let serving = Arc::clone(&server);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let server = Arc::clone(&serving);
                tokio::spawn(async move {
                    let number = server.connections.fetch_add(1, Ordering::SeqCst);
                    let open = server.open.fetch_add(1, Ordering::SeqCst) + 1;
                    server.most.fetch_max(open, Ordering::SeqCst);
                    let _ = server.serve(number, stream).await;
                    server.open.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        let url = format!("http://{address}/file.bin").parse().expect("url");
        (server, url)
    }

    async fn serve(&self, number: usize, mut stream: TcpStream) -> std::io::Result<()> {
        let payload = payload();
        let mut carried = 0_u64;
        loop {
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(stream.read_u8().await?);
            }
            let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
            let range = head
                .split("range: bytes=")
                .nth(1)
                .and_then(|rest| rest.split("\r\n").next())
                .expect("a range");
            let (from, to) = range.split_once('-').expect("from-to");
            let from: u64 = from.parse().expect("from");
            let to = to.parse().map_or(SIZE - 1, |to: u64| to.min(SIZE - 1));
            self.asked.lock().expect("lock").push(from);
            if let Manner::Refuses(status, times) = self.manner
                && number > 0
                && self.refused.fetch_add(1, Ordering::SeqCst) < times
            {
                let answer = format!(
                    "HTTP/1.1 {status} No\r\ncontent-length: 0\r\n\
                     retry-after: 600\r\n\r\n"
                );
                stream.write_all(answer.as_bytes()).await?;
                continue;
            }
            let answer = format!(
                "HTTP/1.1 206 Partial Content\r\ncontent-type: application/octet-stream\r\n\
                 content-range: bytes {from}-{to}/{SIZE}\r\ncontent-length: {}\r\n\r\n",
                to + 1 - from
            );
            stream.write_all(answer.as_bytes()).await?;
            let mut due = Instant::now();
            let mut at = from;
            while at <= to {
                if matches!(self.manner, Manner::FallsSilent) && number == 0 && carried >= FAST {
                    // Until the other side gives the connection up.
                    return stream.read_u8().await.map(drop);
                }
                let slow = match self.manner {
                    Manner::EachSlows => carried >= SIZE / 3,
                    Manner::SlowForGood | Manner::FallsSilent => number > 0 || carried >= FAST,
                    Manner::FirstSlows | Manner::Refuses(..) => number == 0 && carried >= FAST,
                };
                let (piece, rate) = if slow {
                    (512, SLOW_RATE)
                } else {
                    (16_384, FAST_RATE)
                };
                let end = (at + piece).min(to + 1);
                stream
                    .write_all(&payload[at as usize..end as usize])
                    .await?;
                carried += end - at;
                self.sent.fetch_add(end - at, Ordering::SeqCst);
                due += Duration::from_secs_f64((end - at) as f64 / rate);
                at = end;
                tokio::time::sleep_until(due.into()).await;
            }
        }
    }
}

/// Remembers the recorded offsets, as the database does.
#[derive(Default)]
pub(super) struct Recorded(pub(super) Mutex<HashMap<ChunkId, u64>>);

#[async_trait]
impl CheckpointSink for Recorded {
    async fn commit(&self, chunk_id: ChunkId, committed_offset: u64) -> Result<()> {
        let mut recorded = self.0.lock().expect("lock");
        let last = recorded.entry(chunk_id).or_default();
        assert!(*last <= committed_offset, "progress was given up");
        *last = committed_offset;
        Ok(())
    }
}

/// Everything one transfer of these tests needs.
pub(super) struct Bed {
    pub(super) server: Arc<Server>,
    pub(super) url: url::Url,
    pub(super) book: PaceBook,
    pub(super) id: DownloadId,
    pub(super) chunks: Vec<ChunkSpec>,
    pub(super) recorded: Arc<Recorded>,
    pub(super) limits: LimiterRegistry,
    pub(super) cancellation: CancellationToken,
    pub(super) directory: tempfile::TempDir,
    /// Whether the last run's link may be used again.
    pub(super) link_holds: AtomicBool,
}

pub(super) fn rules() -> PaceRules {
    PaceRules {
        slow_for: Duration::from_millis(1200),
        held_over: Duration::from_millis(300),
        drive_for: Duration::from_millis(600),
        waits: [Duration::from_millis(50), Duration::from_millis(200)],
        per_file: Duration::ZERO,
        rest: Duration::from_secs(60),
    }
}

impl Bed {
    pub(super) async fn new(manner: Manner, rules: PaceRules, chunks: u64) -> Self {
        let (server, url) = Server::start(manner).await;
        let book = PaceBook::with_rules(rules);
        book.set_replaces(true);
        book.start(None);
        let length = SIZE / chunks;
        Self {
            server,
            url,
            book,
            id: DownloadId::new(),
            chunks: (0..chunks)
                .map(|index| ChunkSpec {
                    id: ChunkId::new(),
                    start: index * length,
                    end: Some((index + 1) * length),
                    committed: index * length,
                })
                .collect(),
            recorded: Arc::default(),
            limits: LimiterRegistry::new(),
            cancellation: CancellationToken::new(),
            directory: tempfile::tempdir().expect("tempdir"),
            link_holds: AtomicBool::new(false),
        }
    }

    pub(super) fn part(&self) -> std::path::PathBuf {
        self.directory.path().join("file.part")
    }

    /// Runs the transfer while the book is looked at as the queue looks at it.
    pub(super) async fn run(
        &self,
        account: Option<crate::AccountGate>,
    ) -> Result<DownloadOutcome, HttpDownloadError> {
        let pool = ClientPool::default();
        let context = ClientContext {
            key: ClientKey {
                proxy_profile_id: None,
                account_id: None,
                cookie_ref: None,
                auth_profile_id: None,
                auth_revision: 0,
                replay_scope: None,
                tls_revision: 0,
                address_policy: None,
            },
            proxy: None,
            proxy_credentials: None,
            cookie_jar: Arc::default(),
            custom_ca_pem: Vec::new(),
            auth: None,
            replay_scope: None,
        };
        let (client, renewal) = pool.transfer_client(context, true).await.expect("client");
        let hoster = PaceHoster {
            key: "hoster".to_owned(),
            name: "hoster".to_owned(),
        };
        let pace = self.book.file(self.id, hoster);
        let engine = DownloadEngine::new(
            TransferClient::new(client, Some(renewal)),
            self.limits.scoped(rd_limits::TransferScope::default()),
        )
        .with_account(account)
        .with_pace(Some(pace.clone()));
        let mut chunks = self.chunks.clone();
        for chunk in &mut chunks {
            let recorded = self.recorded.0.lock().expect("lock");
            chunk.committed = recorded.get(&chunk.id).copied().unwrap_or(chunk.start);
        }
        let mut request = DownloadRequest::get(self.url.clone(), self.part(), Some(SIZE), chunks);
        request.use_ranges = true;
        let transfer = engine.download(
            request,
            Arc::clone(&self.recorded) as Arc<dyn CheckpointSink>,
            self.cancellation.clone(),
        );
        tokio::pin!(transfer);
        let mut ticks = tokio::time::interval(Duration::from_millis(50));
        let outcome = loop {
            tokio::select! {
                outcome = &mut transfer => break outcome,
                _ = ticks.tick() => self.book.tick(0.0),
            }
        };
        pace.ended(PaceEventKind::FileFinished);
        self.link_holds.store(pace.link_holds(), Ordering::SeqCst);
        outcome
    }

    /// [`Self::run`], stopped after `limit`.
    pub(super) async fn run_for(
        &self,
        limit: Duration,
    ) -> Result<DownloadOutcome, HttpDownloadError> {
        let stop = self.cancellation.clone();
        let stopping = tokio::spawn(async move {
            tokio::time::sleep(limit).await;
            stop.cancel();
        });
        let outcome = self.run(None).await;
        stopping.abort();
        outcome
    }

    pub(super) fn connections(&self) -> usize {
        self.server.connections.load(Ordering::SeqCst)
    }

    pub(super) fn assert_whole(&self) {
        let written = std::fs::read(self.part()).expect("the file");
        assert!(written == payload(), "the file differs");
    }

    pub(super) fn happened(&self, event: PaceEventKind) -> usize {
        let events = self.book.report().events;
        events.iter().filter(|row| row.event == event).count()
    }
}
