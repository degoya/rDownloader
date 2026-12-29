//! Database facade methods for the persistent transfer statistics (RD-110-01).

use anyhow::Result;
use rd_core::Timestamp;

use crate::{
    Database,
    commands::MaintenanceCommand,
    stats_store::{
        self, StatsPruneReport, StatsResolution, StatsRetention, TransferBucket, TransferTotal,
    },
    writer,
};

impl Database {
    /// Every bucket at `resolution` from `since` on, oldest first.
    pub async fn list_transfer_stats(
        &self,
        resolution: StatsResolution,
        since: Timestamp,
    ) -> Result<Vec<TransferBucket>> {
        stats_store::list_buckets(&self.readers, resolution, since).await
    }

    /// The all-time totals by kind and provider; what the metrics counters read.
    pub async fn list_transfer_totals(&self) -> Result<Vec<TransferTotal>> {
        stats_store::list_totals(&self.readers).await
    }

    /// How many rows the statistics hold, buckets and all-time totals together.
    pub async fn count_transfer_stats(&self) -> Result<u64> {
        stats_store::count_rows(&self.readers).await
    }

    /// Empties the statistics tables, the traffic per Usenet server and the speed per hoster with
    /// them, and reports how many rows went (RD-120-34, RD-1100-05, RD-1750-02).
    pub async fn clear_transfer_stats(&self) -> Result<u64> {
        writer::request(&self.writer, |reply| {
            MaintenanceCommand::ClearTransferStats { reply }
        })
        .await
    }

    /// One bounded pass of the retention sweep; repeat while the report says `more`.
    pub async fn prune_transfer_stats(
        &self,
        retention: StatsRetention,
    ) -> Result<StatsPruneReport> {
        writer::request(&self.writer, |reply| {
            MaintenanceCommand::PruneTransferStats { retention, reply }
        })
        .await
    }
}
