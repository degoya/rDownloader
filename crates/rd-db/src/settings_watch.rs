//! Whether the settings document may have changed, learned from `settings.changed` instead of
//! by reading it (RD-1560-23).
//!
//! The power supervision, the subscription poller and the trace exporter read the whole document
//! on every round of their loops, a SQL read every few seconds for values that change a few
//! times a year. Every writer of the document announces its change (`settings.changed`,
//! RD-1480-07), so a loop reads at its start and then only when this says so.
//!
//! The watch subscribes to the live bus, which drops what a slow subscriber did not take: a
//! subscriber that fell behind cannot tell whether a change was among what it lost, so a lag
//! counts as a change. A loop that drains this every few seconds therefore reads again after a
//! burst of more events than the bus holds, which only happens while the service is busy.

use rd_core::{EventEnvelope, EventKind};
use tokio::sync::broadcast::{self, error::RecvError, error::TryRecvError};

use crate::Database;

/// Follows `settings.changed` on the bus; see the module documentation.
#[derive(Debug)]
pub struct SettingsWatch {
    events: broadcast::Receiver<EventEnvelope>,
    /// The bus is gone (the database was dropped); nothing will be announced any more.
    closed: bool,
}

impl SettingsWatch {
    /// Subscribes now. Created before the first read of the document, so a change between the
    /// two is reported rather than missed.
    #[must_use]
    pub fn new(database: &Database) -> Self {
        Self::of(database.subscribe())
    }

    /// The same over a receiver of the bus, for a caller that holds one.
    #[must_use]
    pub fn of(events: broadcast::Receiver<EventEnvelope>) -> Self {
        Self {
            events,
            closed: false,
        }
    }

    /// Whether the document may have changed since the last call, without waiting: for a loop
    /// that has a round of its own anyway.
    pub fn changed(&mut self) -> bool {
        let mut changed = false;
        loop {
            match self.events.try_recv() {
                Ok(event) => changed |= event.kind == EventKind::SettingsChanged,
                Err(TryRecvError::Lagged(_)) => changed = true,
                Err(TryRecvError::Empty) => return changed,
                Err(TryRecvError::Closed) => {
                    self.closed = true;
                    return changed;
                }
            }
        }
    }

    /// Waits for the next change: for a loop that otherwise sleeps. Answers `false` once the bus
    /// is gone, then and every time after, without waiting.
    pub async fn next(&mut self) -> bool {
        while !self.closed {
            match self.events.recv().await {
                Ok(event) if event.kind == EventKind::SettingsChanged => return true,
                Ok(_) => {}
                Err(RecvError::Lagged(_)) => return true,
                Err(RecvError::Closed) => self.closed = true,
            }
        }
        false
    }

    /// Whether the bus is gone; [`SettingsWatch::next`] then never waits.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.closed
    }
}

#[cfg(test)]
mod tests {
    use rd_core::{EventEnvelope, EventKind};
    use tokio::sync::broadcast;

    use super::SettingsWatch;

    fn event(kind: EventKind) -> EventEnvelope {
        EventEnvelope::new(kind, serde_json::json!({}))
    }

    #[test]
    fn only_a_settings_change_or_a_lag_counts() {
        let (sender, receiver) = broadcast::channel(4);
        let mut watch = SettingsWatch::of(receiver);
        assert!(!watch.changed(), "nothing announced");
        let _ = sender.send(event(EventKind::QueueState));
        assert!(!watch.changed(), "another event");
        let _ = sender.send(event(EventKind::SettingsChanged));
        let _ = sender.send(event(EventKind::QueueState));
        assert!(watch.changed());
        assert!(!watch.changed(), "drained");
        for _ in 0..6 {
            let _ = sender.send(event(EventKind::QueueState));
        }
        assert!(watch.changed(), "a lag may have lost a change");
        drop(sender);
        assert!(!watch.changed());
        assert!(watch.is_closed());
    }

    #[tokio::test]
    async fn next_waits_for_a_change_and_ends_with_the_bus() {
        let (sender, receiver) = broadcast::channel(4);
        let mut watch = SettingsWatch::of(receiver);
        let _ = sender.send(event(EventKind::QueueState));
        let _ = sender.send(event(EventKind::SettingsChanged));
        assert!(watch.next().await);
        drop(sender);
        assert!(!watch.next().await);
        assert!(!watch.next().await, "answers at once after the end");
    }
}
