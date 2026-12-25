//! An update of the agent while it is not linked.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use tokio_util::sync::CancellationToken;

use super::{Scene, arguments, running_page, stand_in};
use crate::{link_phase::run_phases, relaunch::Replaced};

/// An update that replaces the program while the agent is not linked ends the run as one while
/// it is linked does: as `Replaced`, so the process continues as the new program (RD-190-07). One
/// watch for the whole run, its baseline the file at the start; a run whose file stays as it was
/// ends without one.
#[tokio::test]
async fn an_update_while_unlinked_hands_over_to_the_new_program() {
    let scene = Scene::new("relaunch");
    let program = scene.directory.join("rdownloader-capture");
    std::fs::write(&program, b"the program as it started").expect("write the program");

    let (args, _) = arguments(true).await;
    let mut around = scene.surroundings();
    around.program = Some(program.clone());
    let cancellation = CancellationToken::new();
    let unchanged = tokio::spawn(run_phases(
        args,
        cancellation.clone(),
        None,
        around,
        stand_in,
    ));
    running_page(&scene).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    cancellation.cancel();
    unchanged
        .await
        .expect("the run ends")
        .expect("no update, no hand-over");

    let (args, _) = arguments(true).await;
    let mut around = scene.surroundings();
    around.program = Some(program.clone());
    let run = tokio::spawn(run_phases(
        args,
        CancellationToken::new(),
        None,
        around,
        stand_in,
    ));
    running_page(&scene).await;
    std::fs::write(&program, b"the updated program, longer than the first").expect("replace it");
    let error = tokio::time::timeout(Duration::from_secs(10), run)
        .await
        .expect("the run ends by itself")
        .expect("the run's task")
        .expect_err("as the replaced program");
    assert_eq!(
        error
            .downcast_ref::<Replaced>()
            .map(|replaced| replaced.program.clone()),
        Some(program)
    );
}

/// An agent that is not linked runs all the same, so the updater that waits for its start gets its
/// answer (RD-1680-03).
#[tokio::test]
async fn an_unlinked_agent_answers_the_updater_that_it_runs() {
    let scene = Scene::new("started");
    let started = Arc::new(AtomicUsize::new(0));
    let counted = started.clone();
    let mut around = scene.surroundings();
    around.started = Arc::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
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
    running_page(&scene).await;
    assert_eq!(started.load(Ordering::SeqCst), 1);
    cancellation.cancel();
    run.await.expect("the run ends").expect("without an error");
}
