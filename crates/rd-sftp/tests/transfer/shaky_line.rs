//! Lines that fall silent or break (RD-1650-18): a stop ends every wait for the server and leaves
//! no connection behind, and a broken transfer goes on where it stopped.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use rd_scheduler::{ExternalRunner, RunOutcome};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{Notify, watch},
};
use tokio_util::sync::CancellationToken;

use crate::{
    fixture_server::{Behaviour, Fixture, RemoteFile},
    support::{Harness, host_key, payload, run_limits},
};

/// The longest a stopped transfer may take. The servers here stay silent for good, and the
/// configured timeout is a minute.
const STOPPED_WITHIN: Duration = Duration::from_secs(2);
/// For a state that has to come; far above what it takes.
const DEADLINE: Duration = Duration::from_secs(20);

impl Fixture {
    /// Returns unless the fixture is to be silent on `step`.
    pub async fn answers(&self, step: &str) {
        let silent = self.behaviour.lock().expect("behaviour").silent_on.clone();
        if let Some((silent, asked)) = silent
            && silent == step
        {
            asked.notify_one();
            std::future::pending::<()>().await;
        }
    }
}

/// What the client finds at the other end of the line.
#[derive(Clone, Copy)]
enum Peer {
    /// Sends `says` and nothing more. The silence begins once the client has sent `after` bytes.
    Silent { says: &'static [u8], after: usize },
    /// The SSH fixture on this port.
    Server(u16),
}

/// A line to a peer that sees when the client hangs up and can break.
struct Line {
    port: u16,
    /// The silent peer owes the client an answer.
    silent: Arc<Notify>,
    /// How many connections are open.
    open: watch::Receiver<usize>,
    /// Ends the connections of now; [`Line::cut`] puts a new one in for the next.
    holds: Arc<Mutex<CancellationToken>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Line {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Line {
    async fn to(peer: Peer) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("address").port();
        let silent = Arc::new(Notify::new());
        let holds = Arc::new(Mutex::new(CancellationToken::new()));
        let (count, open) = watch::channel(0_usize);
        let task = tokio::spawn({
            let (silent, holds) = (Arc::clone(&silent), Arc::clone(&holds));
            async move {
                while let Ok((client, _)) = listener.accept().await {
                    count.send_modify(|open| *open += 1);
                    let (count, silent) = (count.clone(), Arc::clone(&silent));
                    let holds = holds.lock().expect("line").clone();
                    tokio::spawn(async move {
                        tokio::select! {
                            () = holds.cancelled() => {}
                            () = carry(client, peer, &silent) => {}
                        }
                        count.send_modify(|open| *open -= 1);
                    });
                }
            }
        });
        Self {
            port,
            silent,
            open,
            holds,
            task,
        }
    }

    /// Breaks every connection; the next one holds again.
    fn cut(&self) {
        let mut holds = self.holds.lock().expect("line");
        std::mem::take(&mut *holds).cancel();
    }

    /// Waits until the client has closed every connection.
    async fn hung_up(&self) {
        let mut open = self.open.clone();
        tokio::time::timeout(DEADLINE, open.wait_for(|open| *open == 0))
            .await
            .expect("a connection stayed open")
            .expect("the line is there");
    }
}

/// Carries one connection until the client closes it.
async fn carry(client: TcpStream, peer: Peer, silent: &Notify) {
    let (mut from_client, mut to_client) = client.into_split();
    let (mut received, mut silent_after) = (0, None);
    let mut server = match peer {
        Peer::Silent { says, after } => {
            to_client.write_all(says).await.expect("greeting");
            silent_after = Some(after);
            None
        }
        Peer::Server(port) => {
            let server = TcpStream::connect(("127.0.0.1", port))
                .await
                .expect("fixture");
            Some(server.into_split())
        }
    };
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut back = vec![0_u8; 64 * 1024];
    loop {
        let answer = async {
            match server.as_mut() {
                Some((from_server, _)) => from_server.read(&mut back).await.unwrap_or(0),
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            read = from_client.read(&mut buffer) => {
                let read = read.unwrap_or(0);
                if read == 0 {
                    return;
                }
                received += read;
                if silent_after.is_some_and(|after| received >= after) {
                    silent.notify_one();
                }
                if let Some((_, to_server)) = server.as_mut()
                    && to_server.write_all(&buffer[..read]).await.is_err()
                {
                    return;
                }
            }
            read = answer => {
                if read == 0 || to_client.write_all(&back[..read]).await.is_err() {
                    return;
                }
            }
        }
    }
}

/// A harness whose transfers reach the fixture, or silence, through `line`.
async fn harness_behind(line: &Line, mut fixture: Fixture) -> Harness {
    fixture.port = line.port;
    let harness = Harness::start_with(fixture).await;
    harness.allow_first_use_trust().await;
    harness
        .fixture
        .put("/srv/movie.bin", RemoteFile::new(payload()));
    harness
}

/// Stops a transfer once `silent` says the server owes an answer, and checks what is left.
async fn stop_while_silent(harness: &Harness, line: &Line, silent: &Notify) {
    let file = harness.queue("/srv/movie.bin", "movie.bin").await;
    let package = harness.package_of(&file).await;
    let runner = harness.runner();
    let cancellation = CancellationToken::new();
    let running = runner.run(&file, &package, cancellation.clone(), run_limits());
    tokio::pin!(running);
    tokio::select! {
        ended = &mut running => panic!("the transfer ended by itself: {ended:?}"),
        asked = tokio::time::timeout(DEADLINE, silent.notified()) => {
            asked.expect("the transfer never got to the silence");
        }
    }
    cancellation.cancel();
    let outcome = tokio::time::timeout(STOPPED_WITHIN, running)
        .await
        .expect("the stop waited for the server")
        .expect("run");
    assert!(matches!(outcome, RunOutcome::Stopped), "{outcome:?}");
    line.hung_up().await;
    let written = tokio::fs::metadata(harness.part_path(&file)).await;
    assert!(
        written.is_err(),
        "a transfer without a byte left a part file"
    );
}

/// The connection is accepted and the server never names itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_does_not_wait_for_a_server_that_never_greets() {
    let line = Line::to(Peer::Silent {
        says: b"",
        after: 1,
    })
    .await;
    let harness = harness_behind(&line, Fixture::start(host_key()).await).await;
    stop_while_silent(&harness, &line, &line.silent).await;
}

/// The server names itself and never exchanges keys. From here on russh runs the connection in a
/// task of its own, which has to end as well. The client's own name is far shorter than what its
/// half of the key exchange begins with.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_does_not_wait_for_a_server_that_never_exchanges_keys() {
    let line = Line::to(Peer::Silent {
        says: b"SSH-2.0-silent\r\n",
        after: 512,
    })
    .await;
    let harness = harness_behind(&line, Fixture::start(host_key()).await).await;
    stop_while_silent(&harness, &line, &line.silent).await;
}

/// Signing in, and the two answers a transfer needs before its first byte.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_does_not_wait_for_a_sign_in_or_a_first_answer() {
    for step in ["password", "stat", "open"] {
        let fixture = Fixture::start(host_key()).await;
        let line = Line::to(Peer::Server(fixture.port)).await;
        let harness = harness_behind(&line, fixture).await;
        let asked = Arc::new(Notify::new());
        harness.fixture.set_behaviour(Behaviour {
            silent_on: Some((step, Arc::clone(&asked))),
            ..Behaviour::default()
        });
        stop_while_silent(&harness, &line, &asked).await;
    }
}

/// The connection breaks in the middle of the file. What arrived is recorded, and the next
/// attempt fetches the rest.
#[tokio::test(flavor = "multi_thread")]
async fn a_transfer_whose_connection_broke_goes_on_where_it_stopped() {
    breaks_and_brings(payload(), None).await;
}

/// The file was replaced by one of the same size meanwhile, and its date says so.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_changed_since_the_connection_broke_starts_over() {
    let mut content = payload();
    content.reverse();
    let replaced = RemoteFile::new(content.clone()).modified_at(1_780_000_000);
    breaks_and_brings(content, Some(replaced)).await;
}

/// Breaks the first attempt, puts `replaced` in the file's place and expects `content` from the
/// second.
async fn breaks_and_brings(content: Vec<u8>, replaced: Option<RemoteFile>) {
    const ARRIVED: usize = 50_000;
    let fixture = Fixture::start(host_key()).await;
    let line = Line::to(Peer::Server(fixture.port)).await;
    let harness = harness_behind(&line, fixture).await;
    let file = harness.queue("/srv/movie.bin", "movie.bin").await;
    let package = harness.package_of(&file).await;
    harness.fixture.set_behaviour(Behaviour {
        stall_after: Some(ARRIVED),
        ..Behaviour::default()
    });
    let part = harness.part_path(&file);
    let breaks = async {
        tokio::time::timeout(DEADLINE, async {
            while !tokio::fs::metadata(&part)
                .await
                .is_ok_and(|metadata| metadata.len() == ARRIVED as u64)
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the transfer never got that far");
        line.cut();
    };
    let runner = harness.runner();
    let (broken, ()) = tokio::join!(
        runner.run(&file, &package, CancellationToken::new(), run_limits()),
        breaks
    );
    assert!(
        !matches!(broken, Ok(RunOutcome::Fetched { .. } | RunOutcome::Stopped)),
        "{broken:?}"
    );
    let reloaded = harness.reload(&file).await;
    assert_eq!(reloaded.committed_bytes.get(), ARRIVED as u64);

    harness.fixture.set_behaviour(Behaviour::default());
    if let Some(replaced) = replaced {
        harness.fixture.put("/srv/movie.bin", replaced);
    }
    let outcome = harness.run(&reloaded).await;
    assert!(matches!(outcome, RunOutcome::Fetched { .. }), "{outcome:?}");
    let written = tokio::fs::read(&part).await.expect("part file");
    assert!(written == content, "{} bytes arrived", written.len());
}
