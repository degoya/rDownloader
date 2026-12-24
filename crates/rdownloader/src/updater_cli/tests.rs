//! The updater's wait for the version it started, and the proof that version gives itself once
//! its updater is gone (RD-1650-26). No service runs here: a program that does nothing stands
//! in for it, and the test answers its health route.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use rd_update::install::Plan;

/// More than any step here takes; nothing waits this long unless it fails.
const WITHIN: Duration = Duration::from_secs(60);

/// A program that does nothing and ends with the test.
struct Program(Started);

impl Program {
    fn start() -> Self {
        Self(Started::Process(
            std::process::Command::new("sleep")
                .arg("120")
                .no_console_window()
                .spawn()
                .expect("start sleep"),
        ))
    }

    fn id(&self) -> u32 {
        match &self.0 {
            Started::Process(child) => child.id(),
            Started::Unit(_) => unreachable!("started as a child process"),
        }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        if let Started::Process(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// A health route that answers as `version` and counts who asks.
async fn answering(version: &'static str, asked: Arc<AtomicUsize>) -> SocketAddr {
    let app = axum::Router::new().route(
        "/api/v1/health",
        axum::routing::get(move || {
            asked.fetch_add(1, Ordering::SeqCst);
            async move { axum::Json(serde_json::json!({ "version": version })) }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    address
}

async fn until(what: &str, holds: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + WITHIN;
    while !holds() {
        assert!(tokio::time::Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn phase(data: &Path) -> Phase {
    Journal::read(data)
        .expect("journal")
        .expect("written")
        .phase
}

/// A migration that takes longer than a silent start may, with a wait of seconds in place of
/// minutes; `StartWatch`'s own tests count the minutes.
#[tokio::test]
async fn a_start_that_reports_progress_is_waited_for_longer_than_a_silent_one() {
    const VERSION: &str = "2.0.0";
    let directory = tempfile::tempdir().expect("tempdir");
    let data = directory.path().to_path_buf();
    std::fs::create_dir_all(data.join("update")).expect("folder");
    let mut program = Program::start();
    let pid = program.id();
    let folder = data.clone();
    let starting = tokio::spawn(async move {
        // Eight seconds; a silent start is given up after the five of HEALTH_TIMEOUT.
        for step in 0..16 {
            let report = folder.join("update").join("start-progress");
            std::fs::write(report, format!("{pid} {step}")).expect("report");
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let address = answering(VERSION, Arc::default()).await;
        let control = serde_json::json!({
            "address": address.to_string(), "token": "unused", "pid": pid
        });
        std::fs::write(
            folder.join(rd_api::local_control::FILE),
            control.to_string(),
        )
        .expect("control file");
    });
    let outcome = await_answer(&data, 5, &mut program.0, VERSION).await;
    assert_eq!(outcome, Ok(()));
    starting.await.expect("the start");
}

/// The new version answers while the updater still runs, and the updater ends before it could
/// record it: the running version does, so that no later start takes the update back.
#[tokio::test]
async fn a_version_that_answers_is_proven_once_its_updater_is_gone() {
    const VERSION: &str = env!("CARGO_PKG_VERSION");
    let directory = tempfile::tempdir().expect("tempdir");
    let data = directory.path().join("data");
    std::fs::create_dir_all(&data).expect("folder");
    let database = data.join("rdownloader.sqlite3");
    let mut journal = Journal::begin(Plan {
        kind: InstallKind::Portable,
        from_version: "0.0.1".to_owned(),
        target_version: VERSION.to_owned(),
        artifact: directory.path().join("rdownloader.tar.gz"),
        sha256: "00".repeat(32),
        size: 1,
        install_dir: directory.path().to_path_buf(),
        executable: "rdownloader".to_owned(),
        data_dir: data.clone(),
        database: database.clone(),
        database_copy: None,
        service_pid: 1,
        service_args: Vec::new(),
        service_cwd: directory.path().to_path_buf(),
        health_timeout_secs: 90,
        previous_installer: None,
        previous_installer_sha256: None,
    });
    journal.advance(Phase::Switched).expect("journal");
    let updater = UpdaterLock::acquire(&data).expect("lock").expect("free");

    let asked = Arc::new(AtomicUsize::new(0));
    confirm_when_answering(&database, answering(VERSION, Arc::clone(&asked)).await);
    // The second question follows an answer that came while the updater ran.
    until("asked again while the updater runs", || {
        asked.load(Ordering::SeqCst) >= 2
    })
    .await;
    assert_eq!(phase(&data), Phase::Switched, "the updater decides");
    drop(updater);
    until("proven", || phase(&data) == Phase::Verified).await;
}
