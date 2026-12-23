//! Whose turn it is to move a package (RD-1640-06).
//!
//! One package moves once at a time: two passes of the move protocol over the same files each
//! found the other's already gone. And of the packages that go between the same drives one moves
//! at a time, so that a long list of them is one copy after the other and not all at once. Moves
//! between other drives do not wait: a network share that stopped answering keeps the moves from
//! and to it, and no others.

use std::{
    collections::{BTreeSet, HashMap},
    hash::Hash,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

use rd_core::PackageId;
use tokio::sync::OwnedMutexGuard;

/// The drives a move reads from and writes to, by their mount points.
pub(crate) type Route = BTreeSet<PathBuf>;

/// Taken in this order: the package's turn, then its route's, then a folder's.
#[derive(Default)]
pub(crate) struct MoveTurns {
    pub(crate) packages: Turns<PackageId>,
    pub(crate) routes: Turns<Route>,
}

/// One turn per key, passed on in the order it was asked for.
pub(crate) struct Turns<K>(Mutex<HashMap<K, Arc<tokio::sync::Mutex<()>>>>);

impl<K> Default for Turns<K> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<K: Eq + Hash> Turns<K> {
    /// Waits for the turn of `key`; dropping the answer passes it on.
    pub(crate) async fn turn(&self, key: K) -> OwnedMutexGuard<()> {
        let turn = {
            let mut turns = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            // A key nobody holds or waits for is forgotten, so the map stays small.
            turns.retain(|_, turn| Arc::strong_count(turn) > 1);
            Arc::clone(turns.entry(key).or_default())
        };
        turn.lock_owned().await
    }

    /// Whether somebody has the turn of `key` or waits for it.
    pub(crate) fn taken(&self, key: &K) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .is_some_and(|turn| Arc::strong_count(turn) > 1)
    }
}

#[cfg(test)]
mod tests {
    use super::Turns;

    #[tokio::test]
    async fn a_turn_is_one_keys_and_ends_with_its_value() {
        let turns = Turns::default();
        let one = turns.turn("one").await;
        assert!(turns.taken(&"one") && !turns.taken(&"two"));
        // Another key does not wait.
        let two = turns.turn("two").await;
        drop(one);
        assert!(!turns.taken(&"one") && turns.taken(&"two"));
        let again = turns.turn("one").await;
        drop((two, again));
        assert!(!turns.taken(&"one"));
        let _last = turns.turn("three").await;
        assert_eq!(turns.0.lock().expect("turns").len(), 1);
    }
}
