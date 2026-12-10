use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use rd_db::LogQuery;
use rd_diagnostics::{
    capture::{CaptureStats, LogCaptureLayer},
    sink,
};
use tracing_subscriber::layer::SubscriberExt as _;

use super::*;

/// Counts its ticks.
fn counting(ticks: &Arc<AtomicUsize>) -> impl FnMut() -> std::future::Ready<()> + Send + 'static {
    let ticks = Arc::clone(ticks);
    move || {
        ticks.fetch_add(1, Ordering::SeqCst);
        std::future::ready(())
    }
}

async fn wait_for_ticks(ticks: &AtomicUsize, at_least: usize) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while ticks.load(Ordering::SeqCst) < at_least {
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the loop ticks");
}

/// A panic in a watched loop is a line in the log store that names the task (RD-1560-08), not a
/// line on a standard error nobody reads.
#[tokio::test]
async fn a_panic_in_a_supervised_loop_is_a_line_with_its_name_in_the_log_store() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_testkit::temp_database(directory.path()).await;
    let (layer, mut stream) = LogCaptureLayer::with_stats(Arc::new(CaptureStats::default()));
    // This test's runtime has one thread, so the task and its watcher log to this subscriber.
    let _subscriber = tracing::subscriber::set_default(tracing_subscriber::registry().with(layer));

    let watcher = periodic(
        "test.panicking_loop",
        Duration::ZERO,
        Duration::from_millis(10),
        CancellationToken::new(),
        || async {
            panic!("the tick broke");
        },
    );
    tokio::time::timeout(Duration::from_secs(5), watcher)
        .await
        .expect("the watcher sees the end")
        .expect("the watcher itself does not fail");

    sink::drain_now(&mut stream, &database)
        .await
        .expect("drain");
    let records = database
        .query_log_records(&LogQuery {
            code: Some(TASK_PANICKED.to_owned()),
            limit: 10,
            ..LogQuery::default()
        })
        .await
        .expect("query");
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(
        records[0].fields.get("task").map(String::as_str),
        Some("test.panicking_loop")
    );
    assert!(
        records[0]
            .fields
            .get("panic")
            .is_some_and(|panic| panic.contains("the tick broke")),
        "{records:?}"
    );
}

/// After the stop no loop starts another tick (RD-1560-08), and the loop ends.
#[tokio::test]
async fn after_the_stop_no_tick_starts_and_the_loop_ends() {
    let shutdown = CancellationToken::new();
    let ticks = Arc::new(AtomicUsize::new(0));
    let watcher = periodic(
        "test.counting_loop",
        Duration::ZERO,
        Duration::from_millis(5),
        shutdown.clone(),
        counting(&ticks),
    );
    wait_for_ticks(&ticks, 2).await;

    shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(5), watcher)
        .await
        .expect("the loop ends with the stop")
        .expect("watcher");
    let at_stop = ticks.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        ticks.load(Ordering::SeqCst),
        at_stop,
        "a tick after the stop"
    );
}

/// A tick that runs when the stop begins finishes; none follows it.
#[tokio::test]
async fn a_tick_running_at_the_stop_finishes_and_none_follows() {
    let shutdown = CancellationToken::new();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let finished = Arc::new(AtomicUsize::new(0));
    let watcher = {
        let (started, release, finished) = (
            Arc::clone(&started),
            Arc::clone(&release),
            Arc::clone(&finished),
        );
        periodic(
            "test.slow_loop",
            Duration::ZERO,
            Duration::from_millis(1),
            shutdown.clone(),
            move || {
                let (started, release, finished) = (
                    Arc::clone(&started),
                    Arc::clone(&release),
                    Arc::clone(&finished),
                );
                async move {
                    started.notify_one();
                    release.notified().await;
                    finished.fetch_add(1, Ordering::SeqCst);
                }
            },
        )
    };
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the first tick starts");

    shutdown.cancel();
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(5), watcher)
        .await
        .expect("the loop ends after the running tick")
        .expect("watcher");
    assert_eq!(finished.load(Ordering::SeqCst), 1);
}

/// A round that is due when the stop began is not taken, and a pause ends with the stop.
#[tokio::test]
async fn a_due_round_after_the_stop_is_not_taken() {
    let shutdown = CancellationToken::new();
    let mut ticks = Ticks::new(Duration::ZERO, Duration::from_secs(3_600), shutdown.clone());
    assert!(ticks.next().await, "the first round is due at once");
    shutdown.cancel();
    assert!(!ticks.next().await);
    assert!(!ticks.next().await, "and stays over");

    let shutdown = CancellationToken::new();
    let waiting = {
        let shutdown = shutdown.clone();
        tokio::spawn(async move { pause(&shutdown, Duration::from_secs(3_600)).await })
    };
    shutdown.cancel();
    let went_on = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .expect("the pause ends with the stop")
        .expect("task");
    assert!(!went_on);
    assert!(pause(&CancellationToken::new(), Duration::from_millis(1)).await);
}

#[test]
fn a_panic_says_what_it_carried() {
    assert_eq!(panic_text(&"static text"), "static text");
    assert_eq!(panic_text(&String::from("owned text")), "owned text");
    assert_eq!(panic_text(&42_u8), "a panic without a message");
}
