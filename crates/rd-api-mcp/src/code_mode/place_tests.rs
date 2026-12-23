//! A run's place among the runs at once: held until the run has really ended (RD-1620-14).

use std::{sync::Arc, time::Duration};

use serde_json::json;
use tokio::sync::{Semaphore, watch};

use super::{
    engine::{self, Dispatch, LimitKind, Limits, Outcome},
    place_in,
    tests::{BRIEF, SMALL, tools},
};

/// Runs a program into its time limit while its one inner call is under way; `dispatch` sets
/// `begun` first of all. On a busy machine the time can be over before the program reaches the
/// call: such a run has really ended, says nothing about a run under way and is made again with
/// twice the time. A run that reached its call is never made again, whatever became of its place.
async fn time_out_in_the_call(
    places: &Arc<Semaphore>,
    begun: &mut watch::Receiver<bool>,
    dispatch: Dispatch,
) {
    let mut limits = BRIEF;
    while limits.wall <= SMALL.wall {
        let place = place_in(places, SMALL.wall).await.expect("free");
        let (outcome, _) = engine::run(
            "return await rd.call('n', {});".to_owned(),
            limits,
            Arc::clone(&dispatch),
            place,
        )
        .await;
        assert_eq!(outcome, Outcome::Limit(LimitKind::Time));
        // The caller may be answered while the engine is still on its way to the call.
        tokio::select! {
            biased;
            reached = begun.wait_for(|begun| *begun) => {
                reached.expect("the dispatch holds the sender");
                return;
            }
            back = place_in(places, SMALL.wall) => {
                assert!(back.is_some(), "neither the call nor the run's end");
            }
        }
        if *begun.borrow() {
            return;
        }
        limits = Limits {
            wall: limits.wall * 2,
            ..limits
        };
    }
    panic!("no run reached its call");
}

/// A run whose engine is busy past its limit and the grace after it -- here in the call that
/// hands an inner call over, which runs on the engine's thread like a long built-in function --
/// is answered in time and keeps its place until the engine has ended.
#[tokio::test]
async fn a_run_keeps_its_place_until_the_engine_has_ended() {
    let places = Arc::new(Semaphore::new(1));
    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = std::sync::Mutex::new(held);
    let (begin, mut begun) = watch::channel(false);
    let dispatch: Dispatch = Arc::new(move |_, _| {
        begin.send_replace(true);
        let _ = held.lock().expect("the engine's thread alone").recv();
        Box::pin(async { Ok(json!(1)) })
    });
    time_out_in_the_call(&places, &mut begun, dispatch).await;
    assert_eq!(places.available_permits(), 0, "the engine is still busy");
    assert!(
        place_in(&places, Duration::from_millis(50)).await.is_none(),
        "one more program is told that no place is free"
    );
    release.send(()).expect("the engine still waits");
    assert!(
        place_in(&places, Duration::from_secs(60)).await.is_some(),
        "the place comes back with the engine's end"
    );
}

/// The same for an inner call the program no longer waits for.
#[tokio::test]
async fn a_run_keeps_its_place_until_its_inner_calls_have_ended() {
    let places = Arc::new(Semaphore::new(1));
    let finish = Arc::new(tokio::sync::Notify::new());
    let waiting = Arc::clone(&finish);
    let (begin, mut begun) = watch::channel(false);
    let dispatch: Dispatch = Arc::new(move |_, _| {
        begin.send_replace(true);
        let waiting = Arc::clone(&waiting);
        Box::pin(async move {
            waiting.notified().await;
            Ok(json!(1))
        })
    });
    time_out_in_the_call(&places, &mut begun, dispatch).await;
    assert_eq!(places.available_permits(), 0, "the call is still under way");
    finish.notify_one();
    assert!(place_in(&places, Duration::from_secs(60)).await.is_some());
}

/// A run that ends by itself has given its place back when its answer is there.
#[tokio::test]
async fn a_finished_run_has_given_its_place_back() {
    let places = Arc::new(Semaphore::new(1));
    let place = place_in(&places, Duration::ZERO).await.expect("free");
    let (outcome, _) = engine::run("return 1;".to_owned(), SMALL, tools(), place).await;
    assert_eq!(outcome, Outcome::Value(json!(1)));
    assert_eq!(places.available_permits(), 1);
}
