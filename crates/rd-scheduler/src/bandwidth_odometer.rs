//! The odometer of the traffic budgets: all bytes the queue ever committed, those of removed
//! downloads included (RD-1620-16), and where it stood at the last sample.

use anyhow::Result;
use rd_core::BandwidthProfileId;

use crate::SchedulerHandle;

/// Odometer of all committed bytes at the last budget sample, so a restart adds no traffic
/// that happened before it.
pub(super) const BUDGET_BASELINE_KEY: &str = "bandwidth.total_baseline";

impl SchedulerHandle {
    /// Samples the odometer when the profile in force is about to become `next` (RD-1580-01):
    /// the traffic until now is the old profile's, or nobody's, and the new one counts from
    /// here. Left to the next tick, up to fifteen seconds were charged to the wrong profile, and
    /// on an installation without a sample yet to none.
    ///
    /// The first call after a start only sets a missing odometer: what was committed since the
    /// last sample before the stop belongs to the profile the next tick counts for.
    ///
    /// Never fails: the new profile's limits have to apply also when a counter cannot be stored.
    pub(super) async fn sample_before_switch(&self, next: Option<BandwidthProfileId>) {
        let service = self.bandwidth();
        let (applied, switches) = {
            let state = service.state.read().await;
            (state.applied, state.active != next)
        };
        let sampled = if !applied {
            self.start_odometer().await
        } else if switches {
            self.sample_for_the_old_profile().await
        } else {
            Ok(())
        };
        if let Err(error) = sampled {
            tracing::warn!(%error, "the traffic up to a bandwidth profile switch was not sampled");
        }
    }

    async fn start_odometer(&self) -> Result<()> {
        if self.load_budget_baseline().await?.is_none() {
            let total = self.committed_total().await?;
            self.store_budget_baseline(total).await?;
        }
        Ok(())
    }

    async fn sample_for_the_old_profile(&self) -> Result<()> {
        self.record_bandwidth_budget().await?;
        if let Some(baseline) = self.load_budget_baseline().await? {
            // Every counter goes on from this sample, the next profile's among them.
            for budget in self.bandwidth().state.write().await.budgets.values_mut() {
                budget.last_total_bytes = baseline;
            }
        }
        Ok(())
    }

    /// Total committed bytes, removed downloads included — the odometer the budget deltas come from.
    ///
    /// Using the persisted progress rather than the limiters covers every transport,
    /// including the ones that run as external processes and never pass through a bucket.
    pub(super) async fn committed_total(&self) -> Result<u64> {
        self.database.committed_bytes_total().await
    }

    /// The stored odometer, `None` before the first sample. A database error is the caller's
    /// rather than a missing value (audit Q2).
    pub(super) async fn load_budget_baseline(&self) -> Result<Option<u64>> {
        load_baseline(&self.database).await
    }

    pub(super) async fn store_budget_baseline(&self, total: u64) -> Result<()> {
        self.database
            .set_setting(BUDGET_BASELINE_KEY.to_owned(), serde_json::json!(total))
            .await
    }
}

/// The stored odometer of `database`, `None` before the first sample.
pub(super) async fn load_baseline(database: &rd_db::Database) -> Result<Option<u64>> {
    Ok(database
        .get_setting(BUDGET_BASELINE_KEY)
        .await?
        .as_ref()
        .and_then(baseline_of))
}

/// The odometer a stored value holds; any other shape is logged and reads as none.
pub(super) fn baseline_of(value: &serde_json::Value) -> Option<u64> {
    let baseline = value.as_u64();
    if baseline.is_none() {
        tracing::warn!(key = BUDGET_BASELINE_KEY, %value, "the stored traffic odometer is unreadable");
    }
    baseline
}
