//! A local file server whose every byte is told apart by its place, and a download that is half
//! loaded from it (RD-1620-07, RD-1620-08): a file that was put together from the wrong parts,
//! or has zeros where bytes were never fetched, differs from [`PatternServer::payload`].

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use rd_core::{DownloadFile, DownloadId, DownloadState};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use crate::{FileSpec, PackageSpec, SchedulerHandle};

/// Below one chunk's least size, so a transfer is one chunk.
pub(crate) const SIZE: usize = 1024 * 1024;
/// How much of the served file [`half_loaded`] puts on the disk and on record.
pub(crate) const HALF: u64 = SIZE as u64 / 2;

/// What the server does wrong; nothing by default.
#[derive(Clone, Copy, Default)]
pub(crate) struct Flaws {
    /// Every body ends at this offset of the file, and the connection with it.
    pub(crate) breaks_at: Option<usize>,
    pub(crate) etag: Option<&'static str>,
    pub(crate) last_modified: Option<&'static str>,
    /// Serves another content of the same length.
    pub(crate) inverted: bool,
    /// Serves no parts at all.
    pub(crate) no_ranges: bool,
    /// The answer to a range that begins inside the file.
    pub(crate) inside: Inside,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Inside {
    #[default]
    TheRange,
    TheWholeFile,
    APage,
    Forbidden,
}

#[derive(Clone)]
pub(crate) struct PatternServer {
    port: u16,
    pub(crate) payload: Arc<Vec<u8>>,
    /// While set, every request is answered `404`.
    pub(crate) gone: Arc<AtomicBool>,
    /// A body stops before this offset for as long as it stands there, and goes on afterwards.
    pub(crate) stall_at: Arc<AtomicU64>,
    /// Where the body of each `GET` began, in order.
    starts: Arc<Mutex<Vec<u64>>>,
    pub(crate) flaws: Arc<Mutex<Flaws>>,
}

impl PatternServer {
    pub(crate) async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let server = Self {
            port: listener.local_addr().expect("address").port(),
            // Never zero, and no two neighbouring blocks alike.
            payload: Arc::new(
                (0..SIZE)
                    .map(|index| u8::try_from((index + index / 251) % 255 + 1).expect("a byte"))
                    .collect(),
            ),
            gone: Arc::default(),
            stall_at: Arc::new(AtomicU64::new(u64::MAX)),
            starts: Arc::default(),
            flaws: Arc::default(),
        };
        let serving = server.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let serving = serving.clone();
                tokio::spawn(async move { serving.answer(stream).await });
            }
        });
        server
    }

    pub(crate) fn link(&self, name: &str) -> url::Url {
        format!("http://127.0.0.1:{}/{name}", self.port)
            .parse()
            .expect("url")
    }

    pub(crate) fn starts(&self) -> Vec<u64> {
        rd_testkit::lock(&self.starts).clone()
    }

    async fn answer(&self, mut stream: TcpStream) {
        let mut head = Vec::new();
        let mut byte = [0_u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            match stream.read(&mut byte).await {
                Ok(1) => head.push(byte[0]),
                _ => return,
            }
        }
        let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
        if self.gone.load(Ordering::SeqCst) {
            let _ = stream
                .write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
            return;
        }
        let range = head
            .lines()
            .find_map(|line| line.strip_prefix("range:"))
            .and_then(|value| value.trim().strip_prefix("bytes="))
            .and_then(|value| value.split_once('-'))
            .map(|(start, end)| {
                let end = end.parse().map_or(SIZE - 1, |end: usize| end.min(SIZE - 1));
                (start.parse::<usize>().expect("range start"), end)
            });
        let flaws = *rd_testkit::lock(&self.flaws);
        let within = range.is_some_and(|(start, _)| start > 0);
        let refusal = match flaws.inside {
            Inside::APage if within => Some(("200 OK", "<html>please wait</html>")),
            Inside::Forbidden if within => Some(("403 Forbidden", "")),
            _ => None,
        };
        if let Some((status, page)) = refusal {
            let answer = format!(
                "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{page}",
                page.len()
            );
            let _ = stream.write_all(answer.as_bytes()).await;
            return;
        }
        let whole = flaws.no_ranges || (within && flaws.inside == Inside::TheWholeFile);
        let range = range.filter(|_| !whole);
        let (start, end) = range.unwrap_or((0, SIZE - 1));
        let status = if range.is_some() {
            format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{SIZE}\r\n")
        } else {
            "HTTP/1.1 200 OK\r\n".to_owned()
        };
        let header = format!(
            "{status}Content-Length: {}\r\n{}{}{}\
             Content-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
            end + 1 - start,
            if flaws.no_ranges {
                ""
            } else {
                "Accept-Ranges: bytes\r\n"
            },
            flaws
                .etag
                .map(|etag| format!("ETag: \"{etag}\"\r\n"))
                .unwrap_or_default(),
            flaws
                .last_modified
                .map(|date| format!("Last-Modified: {date}\r\n"))
                .unwrap_or_default(),
        );
        if stream.write_all(header.as_bytes()).await.is_err() || head.starts_with("head ") {
            return;
        }
        rd_testkit::lock(&self.starts).push(start as u64);
        let stop = flaws
            .breaks_at
            .map_or(end + 1, |at| at.clamp(start, end + 1));
        for (index, piece) in self.payload[start..stop].chunks(16 * 1024).enumerate() {
            let position = (start + index * 16 * 1024) as u64;
            while position >= self.stall_at.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let mut piece = piece.to_vec();
            if flaws.inverted {
                piece.iter_mut().for_each(|byte| *byte = !*byte);
            }
            if stream.write_all(&piece).await.is_err() {
                return;
            }
        }
    }
}

/// A scheduler over a database in `directory`, whose start has done its storage work and whose
/// failures are final at once.
pub(crate) async fn scheduler(directory: &Path) -> (SchedulerHandle, rd_db::Database) {
    let database = rd_db::Database::open(directory.join("pattern.sqlite3"))
        .await
        .expect("database");
    let scheduler = crate::common::start(directory, &database, 3).await;
    scheduler.storage_recovery_finished().await;
    scheduler
        .update_runtime_settings(crate::RuntimeSettings {
            max_retries: 0,
            ..crate::RuntimeSettings::default()
        })
        .await
        .expect("settings");
    (scheduler, database)
}

/// A paused package `release` with one file `release.bin` per link, and its folder. More than
/// one link are mirrors of one another; the first has the turn.
pub(crate) async fn package(
    scheduler: &SchedulerHandle,
    directory: &Path,
    links: &[url::Url],
) -> (Vec<DownloadFile>, PathBuf) {
    let files = links
        .iter()
        .enumerate()
        .map(|(index, link)| FileSpec {
            mirror_group: (links.len() > 1).then(|| "release".to_owned()),
            skipped: index > 0,
            ..file_spec("release.bin", link)
        })
        .collect();
    package_of(scheduler, directory, files).await
}

/// One HTTP file `name` behind `link`.
pub(crate) fn file_spec(name: &str, link: &url::Url) -> FileSpec {
    FileSpec {
        source: link.clone(),
        ..crate::common::ftp_file(name, rd_core::DownloadKind::Http)
    }
}

/// [`package`] with the files as they are given.
pub(crate) async fn package_of(
    scheduler: &SchedulerHandle,
    directory: &Path,
    files: Vec<FileSpec>,
) -> (Vec<DownloadFile>, PathBuf) {
    let (_, files) = scheduler
        .enqueue_package(
            PackageSpec {
                name: "release".to_owned(),
                destination: directory.join("storage"),
                category_id: None,
                priority: Some(rd_core::DownloadPriority::default()),
                password: None,
                start_paused: true,
                postprocess_level: None,
                script: None,
                enrichment: Vec::new(),
            },
            files,
        )
        .await
        .expect("enqueue");
    (files, directory.join("storage").join("release"))
}

/// Gives `file` what an attempt stopped halfway leaves: a `.part` of the full length whose
/// first half is there, in `folder`, and the chunk that says so. Answers the `.part`.
pub(crate) async fn half_loaded(
    database: &rd_db::Database,
    file: &DownloadFile,
    folder: &Path,
    payload: &[u8],
) -> PathBuf {
    let chunk = rd_core::ChunkId::new();
    let total = payload.len() as u64;
    database
        .prepare_transfer(
            file.id,
            Some(total),
            None,
            None,
            vec![rd_db::PersistedChunk {
                id: chunk,
                start: 0,
                end: Some(total),
                committed: 0,
            }],
        )
        .await
        .expect("plan");
    database
        .checkpoint_chunk(chunk, total / 2)
        .await
        .expect("checkpoint");
    let staging = folder.join(".rdownloader");
    tokio::fs::create_dir_all(&staging).await.expect("staging");
    let part = staging.join(format!("{}.part", file.id));
    let mut bytes = payload.to_vec();
    bytes[payload.len() / 2..].fill(0);
    tokio::fs::write(&part, bytes).await.expect("part");
    part
}

/// Waits until `id` is in `wanted`; a failure on the way to another state ends the test.
pub(crate) async fn until(database: &rd_db::Database, id: DownloadId, wanted: DownloadState) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let row = crate::common::row(database, id).await;
        if row.state == wanted {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline && row.state != DownloadState::Failed,
            "waited for {wanted:?}, the row is {:?}: {:?}",
            row.state,
            row.last_error
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Holds the finished file against what the server serves, byte by byte.
pub(crate) async fn assert_intact(server: &PatternServer, finished: &Path) {
    let bytes = tokio::fs::read(finished).await.expect("the finished file");
    assert_eq!(bytes.len(), server.payload.len(), "the length");
    let wrong = bytes
        .iter()
        .zip(server.payload.iter())
        .position(|(got, wanted)| got != wanted);
    assert_eq!(
        wrong, None,
        "the file is complete by its length, and differs from the source from this byte on"
    );
}
