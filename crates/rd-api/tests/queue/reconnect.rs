//! The reconnect surface.
//!
//! The decision rules are unit-tested next to them; what is checked here is that the feature
//! stays inert until it is both switched on and configured, and that its settings are bounded.
//! Running an actual reconnect needs a router, so the attempts here end at a script that is not
//! there; what they pause and resume around it is real.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::common;

use axum::http::StatusCode;
use common::{get_json, post_json, put_json, test_router};
use serde_json::json;

/// Runs a file until it is told to stop, and notes every start.
#[derive(Default)]
struct RunsUntilStopped {
    started: Mutex<Vec<rd_core::DownloadId>>,
}

impl RunsUntilStopped {
    fn starts_of(&self, id: rd_core::DownloadId) -> usize {
        rd_testkit::lock(&self.started)
            .iter()
            .filter(|started| **started == id)
            .count()
    }
}

#[async_trait::async_trait]
impl rd_scheduler::ExternalRunner for RunsUntilStopped {
    fn kind(&self) -> rd_core::DownloadKind {
        rd_core::DownloadKind::Media
    }

    fn slot_capacity(&self) -> usize {
        4
    }

    fn reuse(&self) -> rd_core::ReuseCapability {
        rd_core::ReuseCapability {
            resume_partial: false,
            recheck_partial: false,
            adopt_completed: false,
            verify_completed: false,
            applies_collision_policy: false,
        }
    }

    async fn run(
        &self,
        file: &rd_core::DownloadFile,
        _package: &rd_core::DownloadPackage,
        cancellation: tokio_util::sync::CancellationToken,
        _limits: rd_scheduler::RunLimits,
    ) -> anyhow::Result<rd_scheduler::RunOutcome> {
        rd_testkit::lock(&self.started).push(file.id);
        cancellation.cancelled().await;
        // A transfer writes its last checkpoint before it is gone.
        tokio::time::sleep(Duration::from_millis(300)).await;
        Ok(rd_scheduler::RunOutcome::Stopped)
    }
}

async fn wait_until(what: &str, mut reached: impl AsyncFnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !reached().await {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A reconnect that was asked for, and what it met.
struct Attempt {
    harness: common::Harness,
    runner: Arc<RunsUntilStopped>,
    /// The file that ran when the attempt began.
    running: rd_core::DownloadId,
    /// The file somebody had paused before.
    paused: rd_core::DownloadId,
    /// The service the attempt asks for its public address.
    _address: rd_testkit::TestServer,
}

impl Attempt {
    async fn ended(&self) {
        wait_until("the attempt ends", async || {
            let (_, body) = get_json(&self.harness.router, "/api/v1/reconnect").await;
            body["phase"] == "idle" && !body["last"].is_null()
        })
        .await;
    }
}

/// One file runs and one was paused by hand; then a reconnect is attempted, with
/// `reconnect_abort_active` as given, and is over.
async fn after_an_attempt(directory: &std::path::Path, abort_active: bool) -> Attempt {
    let address = axum::Router::new().fallback(|| async { "203.0.113.7" });
    let attempt = begin_attempt(directory, abort_active, address).await;
    attempt.ended().await;
    attempt
}

/// [`after_an_attempt`] without the wait for its end; `address` tells the public address.
async fn begin_attempt(
    directory: &std::path::Path,
    abort_active: bool,
    address: axum::Router,
) -> Attempt {
    let runner = Arc::new(RunsUntilStopped::default());
    let harness = common::harness(
        directory,
        common::Options::default()
            .runner(Arc::clone(&runner) as Arc<dyn rd_scheduler::ExternalRunner>),
    )
    .await;
    let package = harness
        .database
        .create_package(rd_db::NewPackage {
            id: rd_core::PackageId::new(),
            name: "Reconnect".to_owned(),
            destination: directory.join("Reconnect").to_string_lossy().into_owned(),
            category_id: None,
            priority: Some(rd_core::DownloadPriority::Normal),
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        })
        .await
        .expect("package");
    let mut files = Vec::new();
    for name in ["running.mkv", "paused.mkv"] {
        let file = harness
            .database
            .create_download(rd_db::NewDownload {
                id: rd_core::DownloadId::new(),
                package_id: package.id,
                source: format!("https://files.example.com/{name}")
                    .parse()
                    .expect("url"),
                file_name: name.to_owned(),
                total_bytes: None,
                expected_checksum: None,
                account_id: None,
                proxy_profile_id: None,
                auth_profile: rd_core::AuthProfileSelection::Auto,
                initial_state: rd_core::DownloadState::Paused,
                kind: rd_core::DownloadKind::Media,
                media: None,
                remote_credential_id: None,
                replay: None,
                mirror_group: None,
                enrichment: Vec::new(),
                secret_fragment: None,
            })
            .await
            .expect("download");
        files.push(file.id);
    }
    let (running, paused) = (files[0], files[1]);
    harness.scheduler.resume(running).await.expect("resume");
    wait_until("the first file runs", async || {
        runner.starts_of(running) == 1
    })
    .await;

    let address = rd_testkit::serve(address).await;
    let (_, mut settings) = get_json(&harness.router, "/api/v1/settings").await;
    settings["admin_login_disabled"] = json!(true);
    settings["reconnect_enabled"] = json!(true);
    settings["reconnect_script"] = json!("no-such-script.sh");
    settings["reconnect_abort_active"] = json!(abort_active);
    settings["reconnect_ip_check_urls"] = json!([address.url("/")]);
    let (status, saved) = put_json(&harness.router, "/api/v1/settings", settings).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let (status, body) = post_json(&harness.router, "/api/v1/reconnect", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    Attempt {
        harness,
        runner,
        running,
        paused,
        _address: address,
    }
}

async fn state_of(harness: &common::Harness, id: rd_core::DownloadId) -> rd_core::DownloadState {
    harness
        .database
        .get_download(id)
        .await
        .expect("read")
        .expect("row")
        .state
}

/// RD-1620-16: what a person paused is not the reconnect's to resume.
#[tokio::test]
async fn an_attempt_resumes_what_it_paused_and_leaves_the_rest_paused() {
    let directory = tempfile::tempdir().expect("tempdir");
    let attempt = after_an_attempt(directory.path(), true).await;
    let (harness, runner) = (&attempt.harness, &attempt.runner);
    let (running, paused) = (attempt.running, attempt.paused);

    assert_eq!(
        state_of(harness, paused).await,
        rd_core::DownloadState::Paused
    );
    wait_until(
        "the transfer paused for the attempt runs again",
        async || runner.starts_of(running) == 2,
    )
    .await;
    assert_eq!(runner.starts_of(paused), 0);
}

/// RD-1630-06: nor what a person pauses, by whichever route, while the attempt has it paused.
#[tokio::test]
async fn a_file_paused_during_the_attempt_stays_paused() {
    for route in ["single", "bulk", "all"] {
        let directory = tempfile::tempdir().expect("tempdir");
        // The attempt stands still at its first question until the test lets it go on.
        let answers = Arc::new(tokio::sync::Semaphore::new(0));
        let gate = Arc::clone(&answers);
        let address = axum::Router::new().fallback(move || {
            let gate = Arc::clone(&gate);
            async move {
                let _answer = gate.acquire().await;
                "203.0.113.7"
            }
        });
        let attempt = begin_attempt(directory.path(), true, address).await;
        let (harness, running) = (&attempt.harness, attempt.running);
        wait_until("the attempt pauses the running file", async || {
            state_of(harness, running).await == rd_core::DownloadState::Paused
        })
        .await;

        let (uri, body) = match route {
            "single" => (format!("/api/v1/downloads/{running}/pause"), json!({})),
            "bulk" => (
                "/api/v1/downloads/bulk".to_owned(),
                json!({ "action": "pause", "ids": [running] }),
            ),
            // "Pause all" names the states it means, and this file is paused for the moment.
            _ => (
                "/api/v1/downloads/bulk".to_owned(),
                json!({ "action": "pause", "filter": { "states": ["queued", "downloading"] } }),
            ),
        };
        let (status, body) = post_json(&harness.router, &uri, body).await;
        assert_eq!(status, StatusCode::OK, "{route}: {body}");
        answers.add_permits(1);
        attempt.ended().await;

        assert_eq!(
            state_of(harness, running).await,
            rd_core::DownloadState::Paused,
            "{route}: the reconnect resumed a file that was paused meanwhile"
        );
        assert_eq!(attempt.runner.starts_of(running), 1, "{route}");
    }
}

/// RD-1640-08: a file the attempt has paused goes on by itself, so no "resume" is offered for it:
/// the rates name it for the web interface, and the tray's figures do not count it as paused.
#[tokio::test]
async fn a_file_the_attempt_paused_is_told_from_one_a_person_paused() {
    let directory = tempfile::tempdir().expect("tempdir");
    let answers = Arc::new(tokio::sync::Semaphore::new(0));
    let gate = Arc::clone(&answers);
    let address = axum::Router::new().fallback(move || {
        let gate = Arc::clone(&gate);
        async move {
            let _answer = gate.acquire().await;
            "203.0.113.7"
        }
    });
    let attempt = begin_attempt(directory.path(), true, address).await;
    let (harness, running) = (&attempt.harness, attempt.running);
    let bearer = crate::capture_queue::controlling_agent(&harness.database).await;
    wait_until("the attempt pauses the running file", async || {
        state_of(harness, running).await == rd_core::DownloadState::Paused
    })
    .await;

    let (_, rates) = get_json(&harness.router, "/api/v1/downloads/rates").await;
    assert_eq!(rates["paused_for_reconnect"], json!([running]), "{rates}");
    let (_, figures) =
        common::get_with_bearer(&harness.router, "/api/v1/capture/summary", &bearer).await;
    assert_eq!(figures["paused"], 1, "only the other one: {figures}");
    assert_eq!(figures["queued"], 1, "it waits for its turn: {figures}");

    answers.add_permits(1);
    wait_until("the attempt lets go of the file", async || {
        let (_, rates) = get_json(&harness.router, "/api/v1/downloads/rates").await;
        rates["paused_for_reconnect"] == json!([])
    })
    .await;
}

#[tokio::test]
async fn an_attempt_that_pauses_nothing_resumes_nothing() {
    let directory = tempfile::tempdir().expect("tempdir");
    let attempt = after_an_attempt(directory.path(), false).await;
    let (harness, runner) = (&attempt.harness, &attempt.runner);
    let (running, paused) = (attempt.running, attempt.paused);

    assert_eq!(
        state_of(harness, paused).await,
        rd_core::DownloadState::Paused
    );
    assert_eq!(
        runner.starts_of(running),
        1,
        "the running one was left alone"
    );
    assert_eq!(runner.starts_of(paused), 0);
}

#[tokio::test]
async fn the_status_reports_an_idle_feature_that_is_switched_off() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;

    let (status, body) = get_json(&router, "/api/v1/reconnect").await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], false, "reconnecting is never on unasked");
    assert_eq!(body["phase"], "idle");
    assert!(body["last"].is_null(), "nothing has been attempted: {body}");
    assert_eq!(body["blocked_hosts"].as_array().map(Vec::len), Some(0));
}

#[tokio::test]
async fn asking_for_one_while_it_is_switched_off_says_so() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;

    let (status, body) = post_json(&router, "/api/v1/reconnect", json!({})).await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "reconnect.disabled");
}

#[tokio::test]
async fn switching_it_on_without_a_script_is_refused_when_it_is_saved() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let (_, settings) = get_json(&router, "/api/v1/settings").await;

    // A reconnect with nothing to run would hold the queue and then do nothing at all.
    let mut invalid = settings.clone();
    invalid["reconnect_enabled"] = json!(true);
    let (status, refused) = put_json(&router, "/api/v1/settings", invalid).await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["code"], "settings.reconnect_script_missing");
}

#[tokio::test]
async fn the_interval_and_the_timeout_have_to_be_usable_spans() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let (_, settings) = get_json(&router, "/api/v1/settings").await;

    for (field, value, code) in [
        (
            "reconnect_min_interval_minutes",
            0,
            "settings.reconnect_interval_invalid",
        ),
        (
            "reconnect_min_interval_minutes",
            1441,
            "settings.reconnect_interval_invalid",
        ),
        (
            "reconnect_timeout_seconds",
            29,
            "settings.reconnect_timeout_invalid",
        ),
        (
            "reconnect_timeout_seconds",
            901,
            "settings.reconnect_timeout_invalid",
        ),
    ] {
        let mut invalid = settings.clone();
        invalid[field] = json!(value);
        let (status, refused) = put_json(&router, "/api/v1/settings", invalid).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{field}={value}: {refused}"
        );
        assert_eq!(refused["code"], code, "{field}={value}");
    }
}

#[tokio::test]
async fn an_address_check_has_to_be_a_web_address() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let (_, settings) = get_json(&router, "/api/v1/settings").await;

    let mut invalid = settings.clone();
    invalid["reconnect_ip_check_urls"] = json!(["file:///etc/passwd"]);
    let (status, refused) = put_json(&router, "/api/v1/settings", invalid).await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert_eq!(refused["code"], "settings.reconnect_url_invalid");
}

#[tokio::test]
async fn a_configured_reconnect_is_accepted_and_reported_as_enabled() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let (_, settings) = get_json(&router, "/api/v1/settings").await;

    let mut configured = settings.clone();
    // A settings write needs the login either set up or deliberately switched off.
    configured["admin_login_disabled"] = json!(true);
    configured["reconnect_enabled"] = json!(true);
    configured["reconnect_script"] = json!("reconnect.sh");
    configured["reconnect_ip_check_urls"] = json!(["https://ip.example/plain"]);
    let (status, saved) = put_json(&router, "/api/v1/settings", configured).await;
    assert_eq!(status, StatusCode::OK, "{saved}");

    let (_, body) = get_json(&router, "/api/v1/reconnect").await;
    assert_eq!(body["enabled"], true, "{body}");
    assert_eq!(body["phase"], "idle", "still nothing running: {body}");
}
