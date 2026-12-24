//! A news server that refuses the login (RD-1650-17): it is left alone for a while, the other
//! servers stand in, and the person reads which one it is.
//!
//! The server here asks for a password, counts how often one is tried and serves its articles
//! to whoever knows it.

use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use rd_core::{Failure, FailureKind};
use rd_db::{Database, NewUsenetServer};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};
use tokio_util::sync::CancellationToken;

use crate::{
    NntpPool, NntpServerConfig,
    test_support::{Articles, article_set, completed, import_single_file, run_limits},
    worker::{FileOutcome, download_file},
};

/// Bounds a test that would otherwise wait for ever; nothing is measured against it.
const HANG: Duration = Duration::from_secs(60);

const USER: &str = "reader-4711";
const PASSWORD: &str = "open-sesame";
/// What the server says to a wrong password, the user name included, as some providers do.
const REFUSAL: &str = "481 Authentication rejected for reader-4711";

struct Server {
    address: SocketAddr,
    logins: Arc<AtomicUsize>,
    /// Connections that may be signed in at once; one more is refused like a wrong password.
    places: Arc<AtomicUsize>,
    password: Arc<Mutex<String>>,
}

impl Server {
    async fn start(articles: Articles) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("listener");
        let server = Self {
            address: listener.local_addr().expect("address"),
            logins: Arc::default(),
            places: Arc::new(AtomicUsize::new(usize::MAX)),
            password: Arc::new(Mutex::new(PASSWORD.to_owned())),
        };
        let (logins, places, password) = (
            Arc::clone(&server.logins),
            Arc::clone(&server.places),
            Arc::clone(&server.password),
        );
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (articles, logins, places, password) = (
                    Arc::clone(&articles),
                    Arc::clone(&logins),
                    Arc::clone(&places),
                    Arc::clone(&password),
                );
                tokio::spawn(async move {
                    let _ = serve(stream, &articles, &logins, &places, &password).await;
                });
            }
        });
        server
    }

    fn config(&self, password: &str, max_connections: u16) -> NntpServerConfig {
        NntpServerConfig {
            host: self.address.ip().to_string(),
            port: self.address.port(),
            tls: false,
            custom_ca_pem: Vec::new(),
            username: Some(USER.to_owned()),
            password: Some(password.to_owned().into()),
            proxy: None,
            max_article_bytes: 64 * 1024,
            max_connections,
        }
    }

    fn logins(&self) -> usize {
        self.logins.load(Ordering::Acquire)
    }
}

async fn serve(
    stream: TcpStream,
    articles: &Articles,
    logins: &AtomicUsize,
    places: &AtomicUsize,
    password: &Mutex<String>,
) -> std::io::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut read = BufReader::new(read);
    write.write_all(b"200 fixture ready\r\n").await?;
    let mut signed_in = false;
    loop {
        let mut line = String::new();
        if read.read_line(&mut line).await? == 0 {
            if signed_in {
                places.fetch_add(1, Ordering::AcqRel);
            }
            return Ok(());
        }
        let line = line.trim_end();
        if line.starts_with("AUTHINFO USER ") {
            write.write_all(b"381 password required\r\n").await?;
        } else if let Some(tried) = line.strip_prefix("AUTHINFO PASS ") {
            logins.fetch_add(1, Ordering::AcqRel);
            let known = tried == *password.lock().expect("password");
            signed_in = known
                && places
                    .try_update(Ordering::AcqRel, Ordering::Acquire, |free| {
                        free.checked_sub(1)
                    })
                    .is_ok();
            let answer = if signed_in { "281 welcome" } else { REFUSAL };
            write.write_all(format!("{answer}\r\n").as_bytes()).await?;
        } else {
            assert!(signed_in, "{line} without a login");
            let requested = line
                .strip_prefix("BODY <")
                .and_then(|rest| rest.strip_suffix('>'))
                .expect("bracketed BODY command");
            let reply = articles
                .get(requested)
                .cloned()
                .flatten()
                .expect("a scripted article");
            write
                .write_all(&crate::test_support::named_answer(reply, requested))
                .await?;
        }
    }
}

/// Downloads a file of `segments` through `pool`; `check` reads the outcome while the folder
/// the file is in still exists.
async fn download(
    segments: &[(String, u64)],
    pool: &NntpPool,
    check: impl FnOnce(anyhow::Result<FileOutcome>),
) {
    let directory = tempfile::tempdir().expect("temporary directory");
    let database = Database::open(directory.path().join("login.sqlite"))
        .await
        .expect("database");
    let file = import_single_file(&database, "file.bin", segments).await;
    let staging = directory.path().join("staging");
    let destination = directory.path().join("destination");
    for folder in [&staging, &destination] {
        tokio::fs::create_dir_all(folder).await.expect("folder");
    }
    let outcome = tokio::time::timeout(
        HANG,
        download_file(
            &database,
            pool,
            &CancellationToken::new(),
            &file,
            &staging,
            &destination,
            &run_limits(),
        ),
    )
    .await
    .expect("the download ended");
    check(outcome);
}

#[tokio::test]
async fn a_refused_login_is_tried_once_and_the_next_server_delivers() {
    let set = article_set(12, &[]);
    let primary = Server::start(Arc::clone(&set.articles)).await;
    let backup = Server::start(Arc::clone(&set.articles)).await;
    let pool = NntpPool::new(vec![
        primary.config("outdated", 4),
        backup.config(PASSWORD, 2),
    ])
    .expect("pool");

    download(&set.segments, &pool, |outcome| {
        let (path, missing) = completed(outcome);
        assert_eq!(missing, 0);
        assert_eq!(std::fs::read(&path).expect("the file"), set.expected);
    })
    .await;

    assert_eq!(primary.logins(), 1, "every connection tried the login");
}

#[tokio::test]
async fn a_refused_login_with_no_other_server_names_the_server_and_not_the_login() {
    let set = article_set(6, &[]);
    let server = Server::start(Arc::clone(&set.articles)).await;
    let pool = NntpPool::new(vec![server.config("outdated", 4)]).expect("pool");

    download(&set.segments, &pool, |outcome| {
        let error = outcome.err().expect("nobody delivers it");
        let failure = error.downcast_ref::<Failure>().expect("a coded failure");
        assert_eq!(failure.code.as_deref(), Some("usenet.login_refused"));
        assert!(
            matches!(
                failure.category,
                FailureKind::Transient {
                    retry_after_seconds: Some(seconds)
                } if seconds > 0
            ),
            "{:?} waits for the server",
            failure.category
        );
        assert_eq!(
            failure.params.get("server"),
            Some(&server.address.ip().to_string())
        );
        let told = serde_json::to_string(failure).expect("json");
        for secret in [USER, "outdated"] {
            assert!(!told.contains(secret), "{told}");
        }
    })
    .await;

    assert_eq!(server.logins(), 1);
}

/// A provider that words its connection limit like a wrong password: while another connection
/// is signed in the login is right, so nothing is locked.
#[tokio::test]
async fn a_refusal_beside_a_signed_in_connection_is_no_wrong_login() {
    let set = article_set(8, &[]);
    let server = Server::start(Arc::clone(&set.articles)).await;
    server.places.store(1, Ordering::Release);
    let pool = NntpPool::new(vec![server.config(PASSWORD, 3)]).expect("pool");

    let fetches = set
        .segments
        .iter()
        .map(|(message_id, _)| pool.fetch_decoded(message_id));
    let fetched = tokio::time::timeout(HANG, futures_util::future::join_all(fetches))
        .await
        .expect("every request ended");
    // One that found every place taken three times may have failed, but by the server's answer.
    for error in fetched.into_iter().filter_map(Result::err) {
        let detail = error.detail();
        assert!(detail.contains("481"), "taken for a wrong login: {detail}");
    }
    pool.fetch_decoded(&set.segments[0].0)
        .await
        .expect("the server is still asked");
}

/// After the lock the login is tried again without anybody's doing, for a provider that refused
/// a right one for a while.
#[tokio::test]
async fn a_login_that_works_again_is_used_after_the_lock() {
    let set = article_set(6, &[]);
    let server = Server::start(Arc::clone(&set.articles)).await;
    let pool = NntpPool::new(vec![server.config("comes later", 3)])
        .expect("pool")
        .with_login_lock(Duration::from_millis(10));
    assert!(pool.fetch_decoded(&set.segments[0].0).await.is_err());
    *server.password.lock().expect("password") = "comes later".to_owned();
    tokio::time::sleep(Duration::from_millis(50)).await;

    download(&set.segments, &pool, |outcome| {
        assert_eq!(completed(outcome).1, 0);
    })
    .await;
}

/// The lock outlives a pool that is built anew for another reason, and ends with the login it
/// is about.
#[tokio::test]
async fn a_changed_login_ends_the_lock_at_once() {
    let set = article_set(4, &[]);
    let server = Server::start(Arc::clone(&set.articles)).await;
    let directory = tempfile::tempdir().expect("temporary directory");
    let database = Database::open(directory.path().join("login.sqlite"))
        .await
        .expect("database");
    let secrets = rd_secrets::SecretStore::open(directory.path().join("secrets"))
        .await
        .expect("secret store");
    let stored = |password_ref: String| NewUsenetServer {
        name: "Main".to_owned(),
        host: server.address.ip().to_string(),
        port: server.address.port(),
        tls: false,
        username: Some(USER.to_owned()),
        password_ref: Some(password_ref),
        proxy_profile_id: None,
        priority: 10,
        max_connections: 2,
        enabled: true,
    };
    let outdated = secrets.put_string("outdated".into()).await.expect("secret");
    let row = database
        .create_usenet_server(stored(outdated))
        .await
        .expect("server");
    let runner = crate::UsenetRunner::new(
        database.clone(),
        secrets.clone(),
        crate::UsenetRunnerConfig::default(),
    );
    let article = &set.segments[0].0;
    let mut events = database.subscribe();

    for cap in [None, None, Some(1)] {
        let pool = runner.pool(cap).await.expect("pool");
        let error = pool.fetch_decoded(article).await.err().expect("refused");
        assert!(!error.detail().contains(USER), "{error}");
        assert_eq!(server.logins(), 1, "tried again while it is locked");
    }

    let mut announced = Vec::new();
    while let Ok(event) = events.try_recv() {
        if event.payload["resource"] == "usenet_login" {
            announced.push(event.payload["name"].clone());
        }
    }
    assert_eq!(announced, ["Main"], "said once, by the server's name");

    let right = secrets.put_string(PASSWORD.into()).await.expect("secret");
    database
        .update_usenet_server(row.id, stored(right))
        .await
        .expect("changed login");
    let pool = runner.pool(None).await.expect("pool");
    pool.fetch_decoded(article).await.expect("article");
    assert_eq!(server.logins(), 2);
}
