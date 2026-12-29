//! Database facade methods for the speed per hoster (RD-1750-02).

use anyhow::Result;
use rd_core::Timestamp;

use crate::{
    Database,
    commands::MaintenanceCommand,
    hoster_speed_store::{self, HosterSpeedFigures},
    writer,
};

impl Database {
    /// Adds one flush of measured figures to today's rows (UTC), in one transaction.
    pub async fn record_hoster_speed(&self, figures: Vec<HosterSpeedFigures>) -> Result<()> {
        self.record_hoster_speed_at(figures, Timestamp::now()).await
    }

    /// [`Self::record_hoster_speed`] on the day `now` falls on.
    pub(crate) async fn record_hoster_speed_at(
        &self,
        figures: Vec<HosterSpeedFigures>,
        now: Timestamp,
    ) -> Result<()> {
        writer::request(&self.writer, |reply| {
            MaintenanceCommand::RecordHosterSpeed {
                figures,
                now,
                reply,
            }
        })
        .await
    }

    /// The figures from the UTC day `since` on, one entry per hoster and delivering service.
    pub async fn list_hoster_speed(
        &self,
        since: jiff::civil::Date,
    ) -> Result<Vec<HosterSpeedFigures>> {
        hoster_speed_store::list(&self.readers, since).await
    }
}
