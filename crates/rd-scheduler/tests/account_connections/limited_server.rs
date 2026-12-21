//! A hoster's file server that limits the connections one account may hold (RD-1600-09): past
//! `limit` open requests it answers `503`, as DDownload's does. The body comes slowly, so the
//! files of a test overlap.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use url::Url;

#[derive(Clone)]
pub(crate) struct LimitedServer {
    pub(crate) port: u16,
    pub(crate) size: u64,
    limit: usize,
    open: Arc<AtomicUsize>,
    /// The most requests that were open at once, refused ones aside.
    pub(crate) peak: Arc<AtomicUsize>,
    pub(crate) refused: Arc<AtomicUsize>,
    /// Connections the account holds elsewhere — another program, another device — counted
    /// against the limit beside the open requests (RD-1610-01).
    occupied: Arc<AtomicUsize>,
}

/// Counts an open request until it is dropped.
struct Open(Arc<AtomicUsize>);

impl Drop for Open {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl LimitedServer {
    pub(crate) async fn start(size: u64, limit: usize) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let server = Self {
            port: listener.local_addr().expect("address").port(),
            size,
            limit,
            open: Arc::new(AtomicUsize::new(0)),
            peak: Arc::new(AtomicUsize::new(0)),
            refused: Arc::new(AtomicUsize::new(0)),
            occupied: Arc::new(AtomicUsize::new(0)),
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

    /// Lets `count` connections be held elsewhere until [`Self::release`].
    pub(crate) fn occupy(&self, count: usize) {
        self.occupied.store(count, Ordering::SeqCst);
    }

    pub(crate) fn release(&self) {
        self.occupied.store(0, Ordering::SeqCst);
    }

    /// The link of the file with code `code`; every file is the same bytes.
    pub(crate) fn link(&self, code: &str) -> Url {
        format!("http://127.0.0.1:{}/d/{code}/file.bin", self.port)
            .parse()
            .expect("link")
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
        let now =
            self.open.fetch_add(1, Ordering::SeqCst) + 1 + self.occupied.load(Ordering::SeqCst);
        let _open = Open(Arc::clone(&self.open));
        if now > self.limit {
            self.refused.fetch_add(1, Ordering::SeqCst);
            let _ = stream
                .write_all(
                    b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
            return;
        }
        self.peak.fetch_max(now, Ordering::SeqCst);
        let head = String::from_utf8_lossy(&head).into_owned();
        let method = head.split(' ').next().unwrap_or_default().to_owned();
        let range = head.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("range")
                .then(|| value.trim().to_owned())
        });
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
            let take = (end + 1 - position).min(piece.len() as u64);
            let take_bytes = usize::try_from(take).expect("piece");
            if stream.write_all(&piece[..take_bytes]).await.is_err() {
                return;
            }
            position += take;
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }
}

fn parse_range(value: &str) -> Option<(u64, u64)> {
    let (start, end) = value.strip_prefix("bytes=")?.split_once('-')?;
    Some((start.parse().ok()?, end.parse().unwrap_or(u64::MAX)))
}
