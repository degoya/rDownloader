//! An agent that was linked and whose keyring is closed (RD-1680-03). The keyring is a value of the
//! test's own, and what each look was allowed to do is recorded.

use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use axum::http::StatusCode;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::{Scene, arguments, client, stand_in, until_answered};
use crate::{
    cli::RunArgs,
    config::{Ask, Connection, Found},
    link_page::tests::TOKEN,
    link_phase::{Surroundings, page_of_running_agent, run_phases},
};

/// A keyring that can be opened, and the looks at it.
#[derive(Default)]
struct Lock {
    open: bool,
    looks: Vec<Ask>,
}

fn connection() -> Found {
    Found::Linked(Connection {
        service: Url::parse("http://127.0.0.1:8710/").expect("a URL"),
        token: TOKEN.to_owned(),
    })
}

/// The surroundings of `scene` with `keyring` behind the look; `opens` says whether that look
/// finds it open.
fn behind(
    scene: &Scene,
    keyring: &Arc<Mutex<Lock>>,
    opens: fn(&Lock, Ask) -> bool,
) -> Surroundings {
    let keyring = keyring.clone();
    let mut around = scene.surroundings();
    around.connect = Arc::new(move |_args: &RunArgs, ask: Ask| {
        let mut keyring = rd_testkit::lock(&keyring);
        keyring.looks.push(ask);
        Ok(if opens(&keyring, ask) {
            connection()
        } else {
            Found::KeyringClosed
        })
    });
    around
}

/// Waits, a few seconds at most, until `reached` says so.
async fn until(what: &str, reached: impl Fn() -> bool) {
    for _ in 0..400 {
        if reached() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never: {what}");
}

#[tokio::test]
async fn the_agent_connects_by_itself_once_the_keyring_opens() {
    let scene = Scene::new("keyring-opens");
    let keyring = Arc::new(Mutex::new(Lock::default()));
    let (args, port) = arguments(false).await;
    let cancellation = CancellationToken::new();
    let run = tokio::spawn(run_phases(
        args,
        cancellation.clone(),
        None,
        behind(&scene, &keyring, |keyring, _| keyring.open),
        stand_in,
    ));
    until("the agent looks again", || {
        rd_testkit::lock(&keyring).looks.len() >= 4
    })
    .await;
    rd_testkit::lock(&keyring).open = true;
    until_answered(&format!("http://127.0.0.1:{port}/flash"), StatusCode::OK).await;
    let looks = rd_testkit::lock(&keyring).looks.clone();
    assert_eq!(looks[0], Ask::Person, "the start may ask");
    assert!(
        looks[1..].iter().all(|ask| *ask == Ask::Quietly),
        "nobody is asked again: {looks:?}"
    );
    assert_eq!(scene.opened(), 0, "it is linked; no page opens by itself");
    cancellation.cancel();
    run.await.expect("the run ends").expect("without an error");
}

/// The person who opens the link page may be asked for the keyring again.
#[tokio::test]
async fn opening_the_link_page_asks_for_the_keyring_again() {
    let scene = Scene::new("keyring-page");
    let keyring = Arc::new(Mutex::new(Lock::default()));
    let (args, port) = arguments(true).await;
    let cancellation = CancellationToken::new();
    let run = tokio::spawn(run_phases(
        args,
        cancellation.clone(),
        None,
        // The first look finds it closed; after that it opens for the person only.
        behind(&scene, &keyring, |keyring, ask| {
            keyring.looks.len() > 1 && ask == Ask::Person
        }),
        stand_in,
    ));
    until("the agent looks by itself", || {
        rd_testkit::lock(&keyring).looks.len() >= 3
    })
    .await;
    // Each of these is a page opened; one of them meets the agent between two looks.
    let page = page_of_running_agent(&scene.directory).expect("the page's address");
    let flash = format!("http://127.0.0.1:{port}/flash");
    // One client for all: building one takes longer than the agent waits between two looks, and
    // on this one thread every page would then meet it in the middle of a look.
    let client = client();
    let mut connected = false;
    for _ in 0..200 {
        let _ = client.get(page.clone()).send().await;
        connected = matches!(
            client.get(&flash).send().await,
            Ok(answer) if answer.status() == StatusCode::OK
        );
        if connected {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(connected, "the opened page brought the token");
    cancellation.cancel();
    run.await.expect("the run ends").expect("without an error");
}

/// A dialog nobody answers holds up neither the page nor the end of the agent, and there is one
/// look at a time.
#[tokio::test]
async fn an_unanswered_dialog_holds_up_nothing() {
    let scene = Scene::new("keyring-dialog");
    let (answer, dialog) = mpsc::channel::<()>();
    let dialog = Mutex::new(dialog);
    let looks = Arc::new(Mutex::new(Vec::new()));
    let counted = looks.clone();
    let mut around = scene.surroundings();
    around.waits.answer = Duration::from_millis(50);
    around.connect = Arc::new(move |_args: &RunArgs, ask: Ask| {
        rd_testkit::lock(&counted).push(ask);
        let _ = rd_testkit::lock(&dialog).recv();
        Ok(Found::KeyringClosed)
    });
    let (args, _) = arguments(true).await;
    let cancellation = CancellationToken::new();
    let run = tokio::spawn(run_phases(
        args,
        cancellation.clone(),
        None,
        around,
        stand_in,
    ));
    super::running_page(&scene).await;
    assert_eq!(*rd_testkit::lock(&looks), [Ask::Person], "one dialog");
    cancellation.cancel();
    tokio::time::timeout(Duration::from_secs(20), run)
        .await
        .expect("it ends beside the open dialog")
        .expect("the run ends")
        .expect("without an error");
    drop(answer);
}
