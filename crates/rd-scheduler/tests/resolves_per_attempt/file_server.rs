//! The local file server of `resolves_per_attempt.rs`: ranges, a stall and a `403` on demand,
//! and a record of every request.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use url::Url;

/// One request the file server saw: its method and its `Range`, as sent.
#[derive(Clone, Debug)]
pub(crate) struct Seen {
    pub(crate) method: String,
    pub(crate) range: Option<String>,
}

/// Serves one file of `size` bytes with ranges and records every request. While `stall_at`
/// holds an offset, a body stops there and the connection stays open without another byte.
#[derive(Clone)]
pub(crate) struct FileServer {
    pub(crate) port: u16,
    pub(crate) size: u64,
    pub(crate) stall_at: Arc<AtomicU64>,
    /// While set, the next GET is answered `403` (what a hoster's file server answers a
    /// link it no longer honours), and the flag clears.
    pub(crate) forbid_next_get: Arc<AtomicBool>,
    pub(crate) seen: Arc<Mutex<Vec<Seen>>>,
}

impl FileServer {
    pub(crate) async fn start(size: u64) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let server = Self {
            port: listener.local_addr().expect("address").port(),
            size,
            stall_at: Arc::new(AtomicU64::new(u64::MAX)),
            forbid_next_get: Arc::new(AtomicBool::new(false)),
            seen: Arc::new(Mutex::new(Vec::new())),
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

    pub(crate) fn link(&self) -> Url {
        format!("http://127.0.0.1:{}/d/abc123/file.bin", self.port)
            .parse()
            .expect("url")
    }

    pub(crate) fn seen(&self) -> Vec<Seen> {
        rd_testkit::lock(&self.seen).clone()
    }

    pub(crate) async fn answer(&self, mut stream: TcpStream) {
        let mut head = Vec::new();
        let mut byte = [0_u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            match stream.read(&mut byte).await {
                Ok(1) => head.push(byte[0]),
                _ => return,
            }
        }
        let head = String::from_utf8_lossy(&head).into_owned();
        let method = head.split(' ').next().unwrap_or_default().to_owned();
        let range = head.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("range")
                .then(|| value.trim().to_owned())
        });
        rd_testkit::lock(&self.seen).push(Seen {
            method: method.clone(),
            range: range.clone(),
        });
        if method == "GET" && self.forbid_next_get.swap(false, Ordering::SeqCst) {
            let _ = stream
                .write_all(
                    b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
            return;
        }
        let (start, end) = range
            .as_deref()
            .and_then(parse_range)
            .map_or((0, self.size - 1), |(start, end)| {
                (start, end.min(self.size - 1))
            });
        let length = end + 1 - start;
        let status = if range.is_some() {
            format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\n",
                self.size
            )
        } else {
            "HTTP/1.1 200 OK\r\n".to_owned()
        };
        let header = format!(
            "{status}Content-Length: {length}\r\nAccept-Ranges: bytes\r\n\
             Content-Type: application/octet-stream\r\nConnection: close\r\n\r\n"
        );
        if stream.write_all(header.as_bytes()).await.is_err() || method == "HEAD" {
            return;
        }
        let piece = vec![0x5a_u8; 64 * 1024];
        let mut position = start;
        while position <= end {
            if position >= self.stall_at.load(Ordering::SeqCst) {
                // Holds the connection until the client lets it go.
                tokio::time::sleep(Duration::from_secs(600)).await;
                return;
            }
            let take = (end + 1 - position).min(piece.len() as u64);
            let take_bytes = usize::try_from(take).expect("piece");
            if stream.write_all(&piece[..take_bytes]).await.is_err() {
                return;
            }
            position += take;
        }
    }
}

/// `bytes=a-b` as two offsets; an open end reads as the last byte the caller allows.
pub(crate) fn parse_range(value: &str) -> Option<(u64, u64)> {
    let (start, end) = value.strip_prefix("bytes=")?.split_once('-')?;
    Some((start.parse().ok()?, end.parse().unwrap_or(u64::MAX)))
}

/// The bytes the file's GETs asked for, summed; an open or missing range counts to the end.
pub(crate) fn requested_bytes(seen: &[Seen], size: u64) -> u64 {
    seen.iter()
        .filter(|request| request.method == "GET")
        .map(|request| {
            let (start, end) = request
                .range
                .as_deref()
                .and_then(parse_range)
                .unwrap_or((0, u64::MAX));
            end.min(size - 1) + 1 - start
        })
        .sum()
}
