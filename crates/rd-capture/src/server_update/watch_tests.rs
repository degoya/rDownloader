use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rd_core::CaptureCommand;
use serde_json::{Value, json};
use tokio::{sync::mpsc, time::Instant};
use tokio_util::sync::CancellationToken;

use super::{Said, Watch};
use crate::{
    client::CaptureClient,
    controls::{self, Controls},
    server_update::{Click, Request, confirm::Question},
};

/// What the scripted service was asked to do, and with which `allow_active`.
type Asked = Arc<Mutex<Vec<(&'static str, bool)>>>;

/// The scripted service: downloads run, so it carries out only what is confirmed.
fn service(reading: Value, asked: Asked) -> Router {
    Router::new()
        .route(
            "/api/v1/capture/server-update",
            get(move || async move { Json(reading) }),
        )
        .route(
            "/api/v1/capture/server-update/restart",
            post(
                |State(asked): State<Asked>, Json(body): Json<Value>| async move {
                    answer(&asked, "restart", &body, json!({ "how": "self" }))
                },
            ),
        )
        .route(
            "/api/v1/capture/server-update/install",
            post(
                |State(asked): State<Asked>, Json(body): Json<Value>| async move {
                    let started = json!({ "state": "downloading", "target_version": "1.25.0" });
                    answer(&asked, "install", &body, started)
                },
            ),
        )
        .with_state(asked)
}

fn answer(asked: &Asked, what: &'static str, body: &Value, started: Value) -> Response {
    let allow_active = body["allow_active"] == true;
    rd_testkit::lock(asked).push((what, allow_active));
    if allow_active {
        return Json(started).into_response();
    }
    let code = match what {
        "restart" => "restart.transfers_active",
        _ => "update.transfers_active",
    };
    let refusal = json!({ "code": code, "params": { "count": 2 } });
    (StatusCode::CONFLICT, Json(refusal)).into_response()
}

/// A watch of the scripted service, and what it says instead of showing it.
struct Desk {
    controls: Controls,
    requests: Option<mpsc::UnboundedReceiver<Click>>,
    watch: Option<Watch>,
    said: mpsc::UnboundedReceiver<String>,
    asked: Asked,
    cancellation: CancellationToken,
    /// Held to the end: dropping it ends the service.
    _server: rd_testkit::TestServer,
}

impl Desk {
    async fn new(reading: Value) -> Self {
        let asked = Asked::default();
        let server = rd_testkit::serve(service(reading, asked.clone())).await;
        let address = rd_testkit::url(&server.url("/"));
        let (controls, inbox) = controls::channels();
        let (say, said) = mpsc::unbounded_channel();
        let watch = Watch {
            client: CaptureClient::confirmed(address.clone(), "token".to_owned())
                .expect("a client of the scripted service"),
            service: address,
            sink: None,
            say: Arc::new(move |text: String| -> Said {
                let _ = say.send(text);
                Box::pin(std::future::ready(()))
            }),
            directory: None,
            reading: None,
            pending: None,
            install_question: Question::default(),
            restart_question: Question::default(),
            shown: None,
        };
        Self {
            controls,
            requests: Some(inbox.server_update),
            watch: Some(watch),
            said,
            asked,
            cancellation: CancellationToken::new(),
            _server: server,
        }
    }

    fn click(&self, command: CaptureCommand) {
        self.controls.pass(controls::action(command));
    }

    /// A click made a minute from now: after a question shown until then, and inside its window.
    fn click_later(&self, request: Request) {
        let at = Instant::now() + Duration::from_secs(60);
        self.controls
            .server_update
            .send(Click { request, at })
            .expect("the watch runs");
    }

    /// Starts the watch; what was clicked before waits in its channel.
    fn start(&mut self) {
        let mut watch = self.watch.take().expect("started once");
        let requests = self.requests.take().expect("started once");
        let cancellation = self.cancellation.clone();
        tokio::spawn(async move { watch.run(cancellation, requests).await });
    }

    async fn next(&mut self) -> String {
        tokio::time::timeout(Duration::from_secs(30), self.said.recv())
            .await
            .expect("a notification within the deadline")
            .expect("the watch runs")
    }

    fn asked(&self) -> Vec<(&'static str, bool)> {
        rd_testkit::lock(&self.asked).clone()
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        self.cancellation.cancel();
    }
}

/// Two clicks on "Restart server" before the question was shown ask once and restart nothing.
/// The click on the update, of which there is none, marks that both were read.
#[tokio::test]
async fn a_double_click_on_restart_asks_once_and_confirms_nothing() {
    let mut desk = Desk::new(json!({
        "may_install": true,
        "restart": { "pending": true, "can_restart": true },
    }))
    .await;
    desk.click(CaptureCommand::RestartServer);
    desk.click(CaptureCommand::RestartServer);
    desk.click(CaptureCommand::InstallServerUpdate);
    desk.start();
    let question = desk.next().await;
    assert!(question.contains("to restart anyway"), "{question}");
    assert_eq!(desk.next().await, "rDownloader is up to date");
    assert_eq!(desk.asked(), [("restart", false)]);
}

/// The same for "Install server update"; the click on the restart, of which none is pending,
/// marks that both were read.
#[tokio::test]
async fn a_double_click_on_install_asks_once_and_confirms_nothing() {
    let mut desk = Desk::new(json!({
        "available": { "version": "1.25.0", "action": "install" },
        "may_install": true,
    }))
    .await;
    desk.click(CaptureCommand::InstallServerUpdate);
    desk.click(CaptureCommand::InstallServerUpdate);
    desk.click(CaptureCommand::RestartServer);
    desk.start();
    let question = desk.next().await;
    assert!(question.contains("to install anyway"), "{question}");
    assert_eq!(desk.next().await, "No restart of rDownloader is pending");
    assert_eq!(desk.asked(), [("install", false)]);
}

/// Click, question, click carries out the restart and the install, and the answer to one is not
/// the answer to the other: each asks its own question.
#[tokio::test]
async fn a_click_after_the_question_confirms_its_own_action_only() {
    let mut desk = Desk::new(json!({
        "available": { "version": "1.25.0", "action": "install" },
        "may_install": true,
        "restart": { "pending": true, "can_restart": true },
    }))
    .await;
    desk.start();
    desk.click(CaptureCommand::RestartServer);
    let question = desk.next().await;
    assert!(question.contains("to restart anyway"), "{question}");
    desk.click_later(Request::Install);
    let question = desk.next().await;
    assert!(question.contains("to install anyway"), "{question}");
    desk.click_later(Request::Restart);
    let started = desk.next().await;
    assert!(started.starts_with("rDownloader restarts"), "{started}");
    desk.click_later(Request::Install);
    let started = desk.next().await;
    assert!(started.starts_with("Installing server update"), "{started}");
    assert_eq!(
        desk.asked(),
        [
            ("restart", false),
            ("install", false),
            ("restart", true),
            ("install", true),
        ]
    );
}

/// A click that came too soon leaves the question open: the next one in time still confirms.
#[tokio::test]
async fn a_click_too_soon_leaves_the_question_open() {
    let mut desk = Desk::new(json!({
        "may_install": true,
        "restart": { "pending": true, "can_restart": true },
    }))
    .await;
    desk.click(CaptureCommand::RestartServer);
    desk.click(CaptureCommand::RestartServer);
    desk.start();
    let question = desk.next().await;
    assert!(question.contains("to restart anyway"), "{question}");
    desk.click_later(Request::Restart);
    let started = desk.next().await;
    assert!(started.starts_with("rDownloader restarts"), "{started}");
    assert_eq!(desk.asked(), [("restart", false), ("restart", true)]);
}
