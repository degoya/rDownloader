//! The spacing of requests that carry one account's key (RD-1591-03).
//!
//! A provider may declare how many requests a second one key may make
//! (`requests_per_second` on its `[[provider.secrets]]` slot): DDownload's API allows three to
//! four. Ten files that start together each made their API calls within the same second, and
//! the ones past the limit failed — a metadata call costs the attempt, and every new attempt is
//! a new premium link. The limit is the key's, not one invocation's, so the reservation book is
//! the process's: every plugin instance that sends the key reserves its time here first.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// When the next request of each `(account, reference)` may go out.
#[derive(Debug, Default)]
pub(crate) struct Pacer {
    next: Mutex<HashMap<(String, String), Instant>>,
}

impl Pacer {
    /// Reserves the next free moment for one request at `now` and answers how long to wait for
    /// it. Requests are spaced `1 s / per_second` apart; a pause longer than that frees the
    /// next one at once, it does not build up credit.
    pub(crate) fn reserve(
        &self,
        account: &str,
        reference: &str,
        per_second: u32,
        now: Instant,
    ) -> Duration {
        let interval = Duration::from_secs(1) / per_second.max(1);
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = next
            .entry((account.to_owned(), reference.to_owned()))
            .or_insert(now);
        let at = (*slot).max(now);
        *slot = at + interval;
        at - now
    }
}

/// The process's book.
pub(crate) static PACER: LazyLock<Pacer> = LazyLock::new(Pacer::default);

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::Pacer;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[test]
    fn ten_requests_at_once_go_out_three_a_second() {
        let pacer = Pacer::default();
        let now = Instant::now();
        let waits: Vec<Duration> = (0..10)
            .map(|_| pacer.reserve("account", "ddownload_api_key", 3, now))
            .collect();
        assert_eq!(waits[0], Duration::ZERO);
        assert!(waits[1] >= MS(333) && waits[1] < MS(334), "{waits:?}");
        assert!(waits[3] >= MS(999) && waits[3] < MS(1001), "{waits:?}");
        assert!(waits[9] >= MS(2999) && waits[9] < MS(3001), "{waits:?}");
        // Never more than three within any second.
        for window in waits.windows(4) {
            assert!(window[3] - window[0] >= MS(999), "{waits:?}");
        }
    }

    #[test]
    fn keys_and_accounts_are_paced_apart() {
        let pacer = Pacer::default();
        let now = Instant::now();
        assert_eq!(
            pacer.reserve("one", "ddownload_api_key", 3, now),
            Duration::ZERO
        );
        assert_eq!(
            pacer.reserve("two", "ddownload_api_key", 3, now),
            Duration::ZERO
        );
        assert_eq!(
            pacer.reserve("one", "katfile_api_key", 3, now),
            Duration::ZERO
        );
        assert!(pacer.reserve("one", "ddownload_api_key", 3, now) > Duration::ZERO);
    }

    #[test]
    fn a_pause_frees_the_next_request_without_building_up_credit() {
        let pacer = Pacer::default();
        let start = Instant::now();
        let _ = pacer.reserve("account", "key", 3, start);
        let later = start + Duration::from_secs(10);
        assert_eq!(pacer.reserve("account", "key", 3, later), Duration::ZERO);
        assert!(pacer.reserve("account", "key", 3, later) >= MS(333));
    }
}
