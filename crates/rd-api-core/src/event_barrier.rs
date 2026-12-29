//! Waiting until a loop on the event bus has handled everything sent so far (RD-1730-05).
//!
//! An event becomes work only when the loop that listens for it gets to it: an automation's run
//! and a notification's text are written then, and until then no table says they are due. Whoever
//! removes what an event is about asks here first. The loop answers in the branch of its
//! `select!` that it polls last, so the answer comes once no event is left to read.

use std::time::Duration;

use tokio::sync::{mpsc, oneshot};

/// How long a loop may take to catch up before the asker does without.
const PATIENCE: Duration = Duration::from_secs(10);

/// The asker's side, kept by the service that owns the loop.
#[derive(Clone)]
pub struct EventBarrier(mpsc::Sender<oneshot::Sender<()>>);

/// The loop's side.
pub(crate) struct BarrierRequests(mpsc::Receiver<oneshot::Sender<()>>);

impl EventBarrier {
    pub(crate) fn new() -> (Self, BarrierRequests) {
        let (sender, receiver) = mpsc::channel(8);
        (Self(sender), BarrierRequests(receiver))
    }

    /// Whether the loop has handled every event sent before this call. `false` when it has not
    /// within ten seconds, or has ended: then nobody knows what is still due.
    pub async fn passed(&self) -> bool {
        let (reply, answer) = oneshot::channel();
        tokio::time::timeout(PATIENCE, async {
            self.0.send(reply).await.is_ok() && answer.await.is_ok()
        })
        .await
        .unwrap_or(false)
    }
}

impl BarrierRequests {
    /// The next asker, to be answered with [`Self::answer`]; `None` once nobody can ask any more.
    pub(crate) async fn next(&mut self) -> Option<oneshot::Sender<()>> {
        self.0.recv().await
    }

    pub(crate) fn answer(asker: oneshot::Sender<()>) {
        let _ = asker.send(());
    }
}

#[cfg(test)]
mod tests {
    use super::{BarrierRequests, EventBarrier};

    #[tokio::test]
    async fn the_answer_comes_after_every_event_sent_before() {
        let (barrier, mut requests) = EventBarrier::new();
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel::<u32>();
        for event in 0..100 {
            events.send(event).expect("open");
        }
        let handled = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counter = std::sync::Arc::clone(&handled);
        let running = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    event = received.recv() => {
                        if event.is_none() {
                            return;
                        }
                        // Handling takes a turn of the runtime, as a database write does.
                        tokio::task::yield_now().await;
                        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                    Some(asker) = requests.next() => BarrierRequests::answer(asker),
                }
            }
        });
        assert!(barrier.passed().await);
        assert_eq!(handled.load(std::sync::atomic::Ordering::SeqCst), 100);
        drop(events);
        running.await.expect("the loop ends");
        assert!(!barrier.passed().await, "a loop that ended answers nobody");
    }
}
