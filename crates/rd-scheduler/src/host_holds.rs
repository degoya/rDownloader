//! Pairs of an account and a hoster the account may not serve for now (RD-1540-01).
//!
//! A multihoster's limit for one hoster (`realdebrid.limit_reached`) holds exactly that pair
//! until the wait the failure names: the account's other hosters keep downloading, and another
//! account that covers the hoster takes its files. In memory, like the IP blocks of `hostblock.rs`
//! and the traffic holds of `account_traffic.rs`; after a restart the first attempt per pair runs
//! into the limit again and holds it again — accepted, nothing to migrate.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use rd_core::{AccountId, Timestamp};

/// One held pair, as the interface and MCP report it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostHold {
    pub account_id: AccountId,
    /// The hoster in [`rd_core::canonical_host`] form.
    pub host: String,
    /// When the account serves the hoster again.
    pub until: Timestamp,
}

/// The held pairs, each with the end of its hold.
#[derive(Clone, Debug, Default)]
pub(crate) struct HostHolds {
    held: Arc<Mutex<HashMap<(AccountId, String), Timestamp>>>,
}

impl HostHolds {
    fn with<T>(&self, apply: impl FnOnce(&mut HashMap<(AccountId, String), Timestamp>) -> T) -> T {
        // A poisoned lock only means a panic elsewhere held it; the map itself is intact.
        let mut held = match self.held.lock() {
            Ok(held) => held,
            Err(poisoned) => poisoned.into_inner(),
        };
        apply(&mut held)
    }

    /// Holds `account` for `host` until `until`, keeping a later end already set.
    pub(crate) fn hold(&self, account: AccountId, host: &str, until: Timestamp) {
        self.with(|held| {
            held.entry((account, host.to_owned()))
                .and_modify(|end| *end = (*end).max(until))
                .or_insert(until);
        });
    }

    /// Until when `account` is held for `host` at `now`; `None` once the hold has ended.
    pub(crate) fn held_until(
        &self,
        account: AccountId,
        host: &str,
        now: Timestamp,
    ) -> Option<Timestamp> {
        self.with(|held| {
            held.retain(|_, until| *until > now);
            held.get(&(account, host.to_owned())).copied()
        })
    }

    /// The pairs held at `now`, the soonest to end first.
    pub(crate) fn list(&self, now: Timestamp) -> Vec<HostHold> {
        let mut holds = self.with(|held| {
            held.retain(|_, until| *until > now);
            held.iter()
                .map(|((account_id, host), until)| HostHold {
                    account_id: *account_id,
                    host: host.clone(),
                    until: *until,
                })
                .collect::<Vec<_>>()
        });
        holds.sort_by(|left, right| {
            left.until
                .cmp(&right.until)
                .then_with(|| left.host.cmp(&right.host))
                .then_with(|| left.account_id.cmp(&right.account_id))
        });
        holds
    }
}

#[cfg(test)]
mod tests {
    use rd_core::{AccountId, SignedDuration, Timestamp};

    use super::HostHolds;

    #[test]
    fn a_hold_covers_its_pair_only_and_ends_on_time() {
        let now = Timestamp::now();
        let (first, second) = (AccountId::new(), AccountId::new());
        let holds = HostHolds::default();
        let until = now + SignedDuration::from_hours(1);
        holds.hold(first, "rapidgator.net", until);

        assert_eq!(holds.held_until(first, "rapidgator.net", now), Some(until));
        assert_eq!(
            holds.held_until(first, "uploaded.net", now),
            None,
            "the account's other hosters are not held"
        );
        assert_eq!(
            holds.held_until(second, "rapidgator.net", now),
            None,
            "another account for the same hoster is not held"
        );
        assert_eq!(holds.held_until(first, "rapidgator.net", until), None);
        assert!(holds.list(until).is_empty());
    }

    #[test]
    fn a_shorter_hold_does_not_cut_a_longer_one() {
        let now = Timestamp::now();
        let account = AccountId::new();
        let holds = HostHolds::default();
        let long = now + SignedDuration::from_hours(2);
        holds.hold(account, "rapidgator.net", long);
        holds.hold(
            account,
            "rapidgator.net",
            now + SignedDuration::from_mins(5),
        );
        assert_eq!(holds.held_until(account, "rapidgator.net", now), Some(long));
    }
}
