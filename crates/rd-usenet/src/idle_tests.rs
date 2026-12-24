//! Connections that rested between two files, and what becomes of them (RD-1650-17).
//!
//! The pool outlives a file, so its connections lie idle until the next one starts, and a
//! news server closes what lies idle. The server here ends every connection it holds at a word
//! from the test, in one of the ways a real one does, and serves whoever connects afterwards.

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use rd_db::Database;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::{Barrier, watch},
};
use tokio_util::sync::CancellationToken;

use crate::{
    NntpPool, NntpServerConfig,
    test_support::{
        article_set, completed, import_single_file, multipart_article, named_answer, run_limits,
    },
    worker::download_file,
};

/// Connections the server allows, and as many as are idle when a test ends them.
const CONNECTIONS: usize = 3;

/// Bounds a test that would otherwise wait for ever; nothing is measured against it.
const HANG: Duration = Duration::from_secs(60);

/// How the server ends the connections it holds.
#[derive(Clone, Copy)]
enum Ending {
    /// Closed at once, after `farewell`.
    Close { farewell: &'static [u8] },
    /// Closed when the next command arrives, without an answer: what a client sees whose
    /// command crosses the server's close on the wire.
    AtTheNextCommand,
}

#[derive(Default)]
struct Connections {
    accepted: AtomicUsize,
    open: AtomicUsize,
    most_open: AtomicUsize,
}

struct Server {
    address: SocketAddr,
    connections: Arc<Connections>,
    end: watch::Sender<Option<Ending>>,
}

impl Server {
    /// Serves `articles`, and a one-byte article for every id that starts with `warm`: those
    /// are answered once [`CONNECTIONS`] of them are asked for, each on its own connection.
    async fn start(articles: HashMap<String, Option<Vec<u8>>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("listener");
        let address = listener.local_addr().expect("address");
        let connections = Arc::new(Connections::default());
        let (end, _) = watch::channel(None);
        let articles = Arc::new(articles);
        let warm = Arc::new(Barrier::new(CONNECTIONS));
        let seen = Arc::clone(&connections);
        let ending = end.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                seen.accepted.fetch_add(1, Ordering::AcqRel);
                let open = seen.open.fetch_add(1, Ordering::AcqRel) + 1;
                seen.most_open.fetch_max(open, Ordering::AcqRel);
                let (seen, articles, warm) =
                    (Arc::clone(&seen), Arc::clone(&articles), Arc::clone(&warm));
                let end = ending.subscribe();
                tokio::spawn(async move {
                    serve(stream, &articles, &warm, end).await;
                    seen.open.fetch_sub(1, Ordering::AcqRel);
                });
            }
        });
        Self {
            address,
            connections,
            end,
        }
    }

    fn config(&self) -> NntpServerConfig {
        NntpServerConfig {
            host: self.address.ip().to_string(),
            port: self.address.port(),
            tls: false,
            custom_ca_pem: Vec::new(),
            username: None,
            password: None,
            proxy: None,
            max_article_bytes: 64 * 1024,
            max_connections: u16::try_from(CONNECTIONS).expect("a few connections"),
        }
    }

    fn pool(&self) -> NntpPool {
        NntpPool::new(vec![self.config()]).expect("pool")
    }

    /// Closes every connection and returns once all of them are gone.
    async fn close_all(&self, farewell: &'static [u8]) {
        self.end.send_replace(Some(Ending::Close { farewell }));
        tokio::time::timeout(HANG, async {
            while self.connections.open.load(Ordering::Acquire) > 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("the server closed its connections");
        // The runtime looks at its sockets when every task waits: once more, now that the last
        // connection is closed, so the client's side knows it too.
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    fn accepted(&self) -> usize {
        self.connections.accepted.load(Ordering::Acquire)
    }
}

async fn serve(
    stream: TcpStream,
    articles: &HashMap<String, Option<Vec<u8>>>,
    warm: &Barrier,
    mut end: watch::Receiver<Option<Ending>>,
) {
    let mut ends = end.borrow_and_update().is_none();
    let mut hangs_up = false;
    let (read, mut write) = stream.into_split();
    let mut read = BufReader::new(read);
    if write.write_all(b"200 fixture ready\r\n").await.is_err() {
        return;
    }
    loop {
        let mut command = String::new();
        let received = tokio::select! {
            biased;
            changed = end.changed(), if ends => {
                ends = false;
                match changed.ok().and_then(|()| *end.borrow()) {
                    Some(Ending::Close { farewell }) => {
                        // The client may be gone already.
                        let _ = write.write_all(farewell).await;
                        return;
                    }
                    Some(Ending::AtTheNextCommand) => hangs_up = true,
                    None => {}
                }
                continue;
            }
            received = read.read_line(&mut command) => received,
        };
        if received.unwrap_or(0) == 0 || hangs_up {
            return;
        }
        let requested = command
            .trim()
            .strip_prefix("BODY <")
            .and_then(|rest| rest.strip_suffix('>'))
            .expect("bracketed BODY command");
        let reply = if requested.starts_with("warm") {
            warm.wait().await;
            multipart_article("warm.bin", 1, 1, 1, &[1])
        } else {
            articles
                .get(requested)
                .cloned()
                .flatten()
                .expect("a scripted article")
        };
        if write
            .write_all(&named_answer(reply, requested))
            .await
            .is_err()
        {
            return;
        }
    }
}

/// Opens every connection the server allows and leaves all of them idle.
async fn warm_up(server: &Server, pool: &NntpPool) {
    let (one, two, three) = tokio::time::timeout(HANG, async {
        tokio::join!(
            pool.fetch_decoded("warm-1@example.test"),
            pool.fetch_decoded("warm-2@example.test"),
            pool.fetch_decoded("warm-3@example.test"),
        )
    })
    .await
    .expect("three connections, one request each");
    for article in [one, two, three] {
        assert_eq!(article.expect("article").article.data, [1]);
    }
    assert_eq!(server.accepted(), CONNECTIONS);
}

/// A file of one article after `ending` has met three idle connections.
async fn a_small_file_after(ending: Ending) {
    let set = article_set(1, &[]);
    let server = Server::start((*set.articles).clone()).await;
    let pool = server.pool();
    warm_up(&server, &pool).await;
    match ending {
        Ending::Close { farewell } => server.close_all(farewell).await,
        Ending::AtTheNextCommand => {
            server.end.send_replace(Some(ending));
        }
    }

    let directory = tempfile::tempdir().expect("temporary directory");
    let database = Database::open(directory.path().join("idle.sqlite"))
        .await
        .expect("database");
    let file = import_single_file(&database, "file.bin", &set.segments).await;
    let staging = directory.path().join("staging");
    let destination = directory.path().join("destination");
    for folder in [&staging, &destination] {
        tokio::fs::create_dir_all(folder).await.expect("folder");
    }
    let outcome = tokio::time::timeout(
        HANG,
        download_file(
            &database,
            &pool,
            &CancellationToken::new(),
            &file,
            &staging,
            &destination,
            &run_limits(),
        ),
    )
    .await
    .expect("the download ended");
    let (path, missing) = completed(outcome);
    assert_eq!(missing, 0);
    assert_eq!(
        tokio::fs::read(&path).await.expect("the file"),
        set.expected
    );
    assert_eq!(
        server.accepted(),
        CONNECTIONS + 1,
        "one new connection serves the file"
    );
}

#[tokio::test]
async fn three_idle_connections_the_server_closed_do_not_fail_a_small_file() {
    a_small_file_after(Ending::Close { farewell: b"" }).await;
}

#[tokio::test]
async fn three_idle_connections_closed_with_a_farewell_do_not_fail_a_small_file() {
    a_small_file_after(Ending::Close {
        farewell: b"400 idle timeout, closing connection\r\n",
    })
    .await;
}

#[tokio::test]
async fn a_close_that_crosses_the_command_costs_no_attempt() {
    a_small_file_after(Ending::AtTheNextCommand).await;
}

/// A line that rested for the limit is replaced although it still works, and has left its place
/// in the server's limit by then: with one connection allowed, the second request gets one.
#[tokio::test]
async fn a_line_that_rested_too_long_is_replaced_before_it_is_used() {
    let set = article_set(3, &[]);
    for (limit, connections) in [(Duration::ZERO, 3), (HANG, 1)] {
        let server = Server::start((*set.articles).clone()).await;
        let mut config = server.config();
        config.max_connections = 1;
        let pool = NntpPool::new(vec![config])
            .expect("pool")
            .with_idle_limit(limit);
        for (message_id, _) in &set.segments {
            tokio::time::timeout(HANG, pool.fetch_decoded(message_id))
                .await
                .expect("the request ended")
                .expect("article");
        }
        assert_eq!(server.accepted(), connections);
    }
}

/// Six articles at once for three closed connections: each is replaced, and the server never
/// has more than its three.
#[tokio::test]
async fn replacements_stay_within_the_servers_limit() {
    let set = article_set(6, &[]);
    let server = Server::start((*set.articles).clone()).await;
    let pool = server.pool();
    warm_up(&server, &pool).await;
    server.close_all(b"").await;

    let fetches = set
        .segments
        .iter()
        .map(|(message_id, _)| pool.fetch_decoded(message_id));
    let fetched = tokio::time::timeout(HANG, futures_util::future::join_all(fetches))
        .await
        .expect("every request ended");
    for article in fetched {
        article.expect("article");
    }
    assert_eq!(
        server.connections.most_open.load(Ordering::Acquire),
        CONNECTIONS
    );
}
