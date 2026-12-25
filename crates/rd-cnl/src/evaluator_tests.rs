//! The process a script is evaluated in: its answer, its end and its place. The child is this
//! test binary, started on one of the two ignored tests below, which are no tests of their own.
//! That the service and the capture agent evaluate through their own `main` is held by
//! `click_and_load_key.rs` in their integration tests.

use std::time::Duration;

use tokio::sync::Semaphore;

use crate::{
    RefusalKind,
    evaluator::{Evaluator, MAX_CONCURRENT, answer, resolve_key},
    pace::Pace,
};

/// Time enough for a script that ends by itself, on a machine under any load.
const PATIENT: Duration = Duration::from_secs(60);

const KEY: [u8; 16] = [0xab; 16];
const PROGRAM: &str =
    "function getKey(){ return ['abababab','abababab','abababab','abababab'].join(''); }";

/// One statement that stays in a built-in function for far longer than any limit here.
const LONG_BUILT_IN: &str = "function getKey(){ var part = 'a'.repeat(1000000); \
     return (part + part).indexOf(part + 'b'); }";

/// The child that evaluates: what `enter` does in a program's `main`. The time is the last
/// argument, which the test harness takes for one more name.
#[test]
#[ignore = "started by the other tests as the evaluating process"]
fn evaluating_child() {
    let time = std::env::args()
        .next_back()
        .and_then(|last| last.parse().ok());
    // Without a time somebody ran the ignored tests; there is nothing to evaluate then.
    if let Some(time) = time {
        std::process::exit(answer(Duration::from_millis(time)));
    }
}

/// A child that neither answers nor ends by itself.
#[test]
#[ignore = "started by the other tests as a process that does not answer"]
fn silent_child() {
    if std::env::args()
        .next_back()
        .is_some_and(|last| last.parse::<u64>().is_ok())
    {
        std::thread::sleep(Duration::from_secs(600));
    }
}

fn evaluator(child: &str, time: Duration) -> Evaluator {
    let mut evaluator = Evaluator::new(
        std::env::current_exe().expect("test binary"),
        [
            "--ignored",
            "--exact",
            "--nocapture",
            "--test-threads=1",
            &format!("evaluator_tests::{child}"),
        ]
        .map(Into::into)
        .to_vec(),
    );
    evaluator.time = time;
    evaluator.startup = PATIENT;
    evaluator
}

#[tokio::test]
async fn a_key_a_script_puts_together_comes_back_from_its_process() {
    let evaluator = evaluator("evaluating_child", PATIENT);
    let reversed =
        "function f(){ return 'babababababababababababababababa'.split('').reverse().join(''); }";
    for script in [PROGRAM, reversed] {
        let key = resolve_key(script, Some(&evaluator)).await;
        assert_eq!(
            key.map_err(|refusal| refusal.source.to_string()),
            Ok(KEY),
            "{script}"
        );
    }
    assert_eq!(evaluator.places.available_permits(), MAX_CONCURRENT);
}

/// The limit holds inside a built-in function: when the caller has its answer, the process has
/// ended and its place is free. Told by the place, not by a clock.
#[tokio::test]
async fn an_evaluation_past_its_time_has_ended_when_the_caller_is_told() {
    let evaluator = evaluator("evaluating_child", Duration::from_millis(250));
    for script in [LONG_BUILT_IN, "function getKey(){ while(true){} }"] {
        let refusal = resolve_key(script, Some(&evaluator))
            .await
            .expect_err("a script past its time has no key");
        assert_eq!(refusal.kind, RefusalKind::InvalidKey, "{script}");
        assert_eq!(
            evaluator.places.available_permits(),
            MAX_CONCURRENT,
            "{script}: {:#}",
            refusal.source
        );
    }
}

/// A process that does not answer is ended from outside.
#[tokio::test]
async fn a_process_that_does_not_answer_is_ended() {
    let mut evaluator = evaluator("silent_child", Duration::from_millis(50));
    evaluator.startup = Duration::from_millis(500);
    let refusal = resolve_key(PROGRAM, Some(&evaluator))
        .await
        .expect_err("no answer is no key");
    assert_eq!(refusal.kind, RefusalKind::InvalidKey);
    assert_eq!(evaluator.places.available_permits(), MAX_CONCURRENT);
}

/// A caller that goes away -- a closed connection -- leaves no process and no place behind.
#[tokio::test]
async fn a_caller_that_goes_away_leaves_no_place_taken() {
    let mut evaluator = evaluator("silent_child", Duration::from_millis(50));
    evaluator.startup = Duration::from_millis(500);
    let left = tokio::time::timeout(
        Duration::from_millis(50),
        resolve_key(PROGRAM, Some(&evaluator)),
    )
    .await;
    assert!(left.is_err(), "the caller left before there was an answer");
    let every = u32::try_from(MAX_CONCURRENT).expect("a small cap");
    let free = tokio::time::timeout(PATIENT, evaluator.places.acquire_many(every)).await;
    assert!(matches!(free, Ok(Ok(_))), "the place comes back");
}

/// With every place taken a script is refused at once, and a key that needs none is still read:
/// other hand-overs go on meanwhile.
#[tokio::test]
async fn a_script_without_a_free_place_is_refused_and_a_plain_key_is_not() {
    let mut evaluator = evaluator("evaluating_child", PATIENT);
    evaluator.places = std::sync::Arc::new(Semaphore::new(0));
    let refusal = resolve_key(PROGRAM, Some(&evaluator))
        .await
        .expect_err("no place is free");
    assert_eq!(refusal.kind, RefusalKind::RateLimited);
    for plain in [
        "abababababababababababababababab",
        "function f(){ return 'abababababababababababababababab'; }",
    ] {
        let key = resolve_key(plain, Some(&evaluator)).await;
        assert_eq!(key.ok(), Some(KEY), "{plain}");
    }
}

/// Scripts are evaluated at a pace; past it one is refused before a process starts.
#[tokio::test]
async fn scripts_past_the_pace_are_refused() {
    let mut evaluator = evaluator("evaluating_child", PATIENT);
    evaluator.pace = Pace::new(1, Duration::from_secs(3600));
    assert!(resolve_key(PROGRAM, Some(&evaluator)).await.is_ok());
    let refusal = resolve_key(PROGRAM, Some(&evaluator))
        .await
        .expect_err("one per window");
    assert_eq!(refusal.kind, RefusalKind::RateLimited);
    assert_eq!(evaluator.places.available_permits(), MAX_CONCURRENT);
}

/// A program that never called `enter` evaluates nothing, rather than without the limit.
#[tokio::test]
async fn without_an_evaluator_a_script_is_refused_and_a_plain_key_is_read() {
    let refusal = resolve_key(PROGRAM, None).await.expect_err("no evaluator");
    assert_eq!(refusal.kind, RefusalKind::InvalidKey);
    let key = resolve_key("abababababababababababababababab", None).await;
    assert_eq!(key.ok(), Some(KEY));
}
