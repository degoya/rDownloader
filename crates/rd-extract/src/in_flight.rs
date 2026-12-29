//! Which packages the pipeline has, so an automatic trigger queues none twice.

use std::collections::{HashMap, HashSet};

use rd_core::PackageId;

use crate::ExtractionTrigger;

/// Packages queued for or running in the pipeline, with how many jobs each has.
///
/// A set was not enough: a manual trigger queues a second job while the first still waits, and
/// the first one finishing took the package off the set while the second was still to come, so
/// `pending` said nothing was left and an automatic trigger could queue a third.
#[derive(Default)]
pub(crate) struct InFlight(HashMap<PackageId, usize>);

impl InFlight {
    /// Counts one more job for `package_id`; `false` when an automatic trigger finds one
    /// already queued, which it then leaves alone.
    pub(crate) fn claim(&mut self, package_id: PackageId, trigger: ExtractionTrigger) -> bool {
        if trigger == ExtractionTrigger::Auto && self.0.contains_key(&package_id) {
            return false;
        }
        *self.0.entry(package_id).or_default() += 1;
        true
    }

    /// One job for `package_id` ended, or was never queued.
    pub(crate) fn release(&mut self, package_id: PackageId) {
        if let Some(count) = self.0.get_mut(&package_id) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.0.remove(&package_id);
            }
        }
    }

    pub(crate) fn contains(&self, package_id: PackageId) -> bool {
        self.0.contains_key(&package_id)
    }

    pub(crate) fn packages(&self) -> HashSet<PackageId> {
        self.0.keys().copied().collect()
    }
}
