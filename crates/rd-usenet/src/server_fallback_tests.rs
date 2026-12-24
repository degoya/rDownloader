//! What a file does with several news servers (RD-1650-27): an article the first one sends
//! damaged comes from the next, a file nobody can deliver says why for every server, and an
//! article's own name does not rename the file.

use std::{collections::HashMap, net::SocketAddr, sync::Arc, time::Duration};

use rd_core::{Failure, NzbFileStatus, NzbSegmentState};
use rd_db::Database;
use tokio_util::sync::CancellationToken;

use crate::{
    NntpPool, NntpServerConfig,
    test_support::{
        Articles, Faults, FixtureBehaviour, FixtureTiming, Gate, TRANSIENT_STATUS, article_set,
        completed, import_single_file, multipart_article, payload, reload, run_limits,
        spawn_fixture, spawn_fixture_with, states,
    },
    worker::{FileOutcome, download_file},
};

/// One imported file, and the servers it is asked of in this order.
struct Case {
    database: Database,
    file: NzbFileStatus,
    pool: NntpPool,
    directory: tempfile::TempDir,
}

impl Case {
    async fn new(subject: &str, segments: &[(String, u64)], servers: &[SocketAddr]) -> Self {
        let directory = tempfile::tempdir().expect("temporary directory");
        let database = Database::open(directory.path().join("fallback.sqlite"))
            .await
            .expect("database");
        let file = import_single_file(&database, subject, segments).await;
        let pool = NntpPool::new(
            servers
                .iter()
                .map(|address| NntpServerConfig {
                    host: address.ip().to_string(),
                    port: address.port(),
                    tls: false,
                    custom_ca_pem: Vec::new(),
                    username: None,
                    password: None,
                    proxy: None,
                    max_article_bytes: 64 * 1024,
                    max_connections: 2,
                })
                .collect(),
        )
        .expect("pool");
        Self {
            database,
            file,
            pool,
            directory,
        }
    }

    async fn download(&self) -> anyhow::Result<FileOutcome> {
        let staging = self.directory.path().join("staging");
        let destination = self.directory.path().join("destination");
        tokio::fs::create_dir_all(&staging).await.expect("staging");
        tokio::fs::create_dir_all(&destination)
            .await
            .expect("destination");
        download_file(
            &self.database,
            &self.pool,
            &CancellationToken::new(),
            &self.file,
            &staging,
            &destination,
            &run_limits(),
        )
        .await
    }

    /// The error of a file that must not come through.
    async fn refused(&self) -> anyhow::Error {
        self.download().await.err().expect("no server delivers it")
    }
}

/// The reason a file that will be tried again carries for the user.
fn detail(error: &anyhow::Error) -> &str {
    let failure = error.downcast_ref::<Failure>().expect("a coded failure");
    assert_eq!(failure.code.as_deref(), Some("usenet.server_unavailable"));
    failure.params.get("detail").expect("the reason")
}

#[tokio::test]
async fn an_article_damaged_on_the_first_server_comes_from_the_next() {
    let set = article_set(3, &[]);
    let (primary, primary_log) = spawn_fixture_with(
        Arc::clone(&set.articles),
        FixtureTiming::default(),
        FixtureBehaviour::with(Faults::corrupt(99)),
    )
    .await;
    let (backup, backup_log) =
        spawn_fixture(Arc::clone(&set.articles), FixtureTiming::default()).await;
    let case = Case::new("file.bin", &set.segments, &[primary, backup]).await;

    let (path, missing) = completed(case.download().await);

    assert_eq!(missing, 0, "a damaged article is not a missing one");
    assert_eq!(
        tokio::fs::read(&path).await.expect("assembled file"),
        set.expected
    );
    for (message_id, _) in &set.segments {
        let asked = |requests: Vec<String>| requests.iter().filter(|id| *id == message_id).count();
        assert_eq!(asked(primary_log.requests()), 3, "{message_id}: primary");
        assert_eq!(asked(backup_log.requests()), 1, "{message_id}: backup");
    }
    for segment in reload(&case.database, &case.file).await.segments {
        assert_eq!(segment.state, NzbSegmentState::Completed);
        assert_eq!(segment.server_attempts, 2, "the backup was used");
    }
}

#[tokio::test]
async fn an_article_no_server_has_names_the_answer_of_each() {
    let set = article_set(1, &[1]);
    let (primary, _) = spawn_fixture(Arc::clone(&set.articles), FixtureTiming::default()).await;
    let (backup, _) = spawn_fixture(Arc::clone(&set.articles), FixtureTiming::default()).await;
    let case = Case::new("file.bin", &set.segments, &[primary, backup]).await;

    let message = case.refused().await.to_string();

    assert_eq!(
        message.matches("430 No such article").count(),
        2,
        "{message}"
    );
}

/// The servers fail differently; the user reads both reasons, the damaged article's too.
#[tokio::test]
async fn servers_that_fail_differently_are_each_named_with_their_reason() {
    let set = article_set(1, &[]);
    let (damaged, _) = spawn_fixture_with(
        Arc::clone(&set.articles),
        FixtureTiming::default(),
        FixtureBehaviour::with(Faults::corrupt(99)),
    )
    .await;
    let (offline, _) = spawn_fixture_with(
        Arc::clone(&set.articles),
        FixtureTiming::default(),
        FixtureBehaviour::with(Faults::transient(99)),
    )
    .await;
    let case = Case::new("file.bin", &set.segments, &[damaged, offline]).await;

    let error = case.refused().await;
    let detail = detail(&error);

    assert!(detail.contains("yEnc CRC32 mismatch"), "{detail}");
    assert!(detail.contains(TRANSIENT_STATUS), "{detail}");
}

/// RA-TR-04: a server's failure keeps its cause, not only the context it was given.
#[tokio::test]
async fn a_refused_connection_is_named_with_its_cause() {
    // Bound and never listening: the port stays this test's, and a connection is refused.
    let socket = tokio::net::TcpSocket::new_v4().expect("socket");
    socket
        .bind("127.0.0.1:0".parse().expect("address"))
        .expect("bind");
    let closed = socket.local_addr().expect("address");
    let set = article_set(1, &[]);
    let case = Case::new("file.bin", &set.segments, &[closed]).await;

    let error = case.refused().await;
    let detail = detail(&error);

    let context = format!("connect NNTP server {closed}");
    let (_, cause) = detail.split_once(&context).expect(detail);
    assert!(cause.contains("os error"), "{detail}");
}

/// A file of two articles that name it differently, the second answered only once the first is
/// written; the name the file ends up with.
async fn name_after_two_names(subject: &str) -> String {
    let parts = [payload(300, 1), payload(300, 2)];
    let articles: Articles = Arc::new(HashMap::from([
        (
            "part-1@example.test".to_owned(),
            Some(multipart_article("release.rar", 1, 600, 1, &parts[0])),
        ),
        (
            "part-2@example.test".to_owned(),
            Some(multipart_article("obfuscated.bin", 2, 600, 301, &parts[1])),
        ),
    ]));
    let segments = [
        ("part-1@example.test".to_owned(), 300),
        ("part-2@example.test".to_owned(), 300),
    ];
    let gate = Gate::on("part-2@example.test");
    let (address, _) = spawn_fixture_with(
        articles,
        FixtureTiming::default(),
        FixtureBehaviour {
            gate: Some(gate.clone()),
            ..FixtureBehaviour::default()
        },
    )
    .await;
    let case = Case::new(subject, &segments, &[address]).await;

    let first_written = async {
        while states(&case.database, &case.file).await[0] != NzbSegmentState::Completed {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        gate.open();
    };
    let (outcome, ()) = tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(case.download(), first_written)
    })
    .await
    .expect("both articles arrive");

    let (path, missing) = completed(outcome);
    assert_eq!(missing, 0);
    assert_eq!(
        tokio::fs::read(&path).await.expect("assembled file"),
        parts.concat()
    );
    path.file_name()
        .expect("file name")
        .to_string_lossy()
        .into_owned()
}

#[tokio::test]
async fn differing_part_names_keep_the_first_when_the_subject_has_none() {
    assert_eq!(
        name_after_two_names("A release without a name (1/2)").await,
        "release.rar"
    );
}

#[tokio::test]
async fn differing_part_names_give_way_to_the_name_in_the_subject() {
    assert_eq!(
        name_after_two_names(r#"[1/1] - "from-the-subject.rar" yEnc (1/2)"#).await,
        "from-the-subject.rar"
    );
}
