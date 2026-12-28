//! The transfers' pace on the queue's side (RD-1710-02): whose transfer it is, the look once a
//! second, and what of it survives a restart.
//!
//! The report is kept because a restart is the first thing somebody tries when a download became
//! slow, and the report has to show what was before it.

use std::collections::HashMap;

use anyhow::Result;
use rd_core::{DownloadFile, DownloadId, Timestamp};
use rd_http::{
    DownloadOutcome, FilePace, HttpDownloadError, PaceEventKind, PaceHoster, PaceReport, SlowReason,
};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::SchedulerHandle;

const PACE_KEY: &str = "transfers.pace";

/// The name of a hoster no plugin serves.
const NO_PLUGIN: &str = "direct";

#[derive(Default, Deserialize, Serialize)]
struct Kept {
    #[serde(default)]
    report: PaceReport,
    /// Hosters that refused to continue a file on a new connection, and until when.
    #[serde(default)]
    left_alone: Vec<(String, Timestamp)>,
}

/// What an attempt's outcome is called in the report.
pub(crate) const fn ended(
    outcome: &std::result::Result<DownloadOutcome, HttpDownloadError>,
) -> PaceEventKind {
    match outcome {
        Ok(DownloadOutcome::Complete) => PaceEventKind::FileFinished,
        Ok(DownloadOutcome::Paused) => PaceEventKind::FileStopped,
        Err(_) => PaceEventKind::FileFailed,
    }
}

impl SchedulerHandle {
    /// The page of `file`, fetched from `address`. Its hoster is the account's provider, else the
    /// plugin that serves the link, else the server itself, whose name stays in memory.
    pub(crate) async fn file_pace(&self, file: &DownloadFile, address: &Url) -> FilePace {
        let account = match file.account_id {
            Some(id) => self.database.get_account(id).await.unwrap_or_else(|error| {
                tracing::debug!(%error, "the account of a transfer was not read");
                None
            }),
            None => None,
        };
        let plugin = account
            .map(|account| account.provider)
            .or_else(|| self.resolvers.free_resolver_slug(&file.source));
        let hoster = match plugin {
            Some(plugin) => PaceHoster {
                key: plugin.clone(),
                name: plugin,
            },
            None => PaceHoster {
                key: format!("{NO_PLUGIN}:{}", address.host_str().unwrap_or_default()),
                name: NO_PLUGIN.to_owned(),
            },
        };
        self.pace.file(file.id, hoster)
    }

    /// Reads what the transfers counted in the last second.
    pub(crate) async fn look_at_pace(&self) {
        let followed = self.pace.running();
        let beside: u64 = self
            .rates
            .rates()
            .iter()
            .filter(|(id, _)| !followed.contains(id))
            .map(|(_, rate)| rate)
            .sum();
        self.pace.tick(beside as f64);
        // It holds for a month, so not even a crash may lose it.
        if self.pace.take_refused() {
            self.keep_pace().await;
        }
    }

    /// Why a running transfer is slow, where the measurement shows it.
    #[must_use]
    pub fn slow_reasons(&self) -> HashMap<DownloadId, SlowReason> {
        self.pace.reasons()
    }

    /// The transfers' pace of the last two hours, for the diagnostics.
    #[must_use]
    pub fn pace_report(&self) -> PaceReport {
        self.pace.report()
    }

    pub(crate) async fn restore_pace(&self) {
        let kept = match self.database.get_setting(PACE_KEY).await {
            Ok(Some(stored)) => serde_json::from_value(stored).unwrap_or_else(|error| {
                tracing::warn!(%error, "the kept transfer pace could not be read");
                Kept::default()
            }),
            Ok(None) => Kept::default(),
            Err(error) => {
                tracing::warn!(%error, "the kept transfer pace could not be read");
                Kept::default()
            }
        };
        self.pace.leave_alone(kept.left_alone);
        self.pace.start(Some(kept.report));
    }

    /// Writes the report down, unless nothing was transferred since the last time.
    pub(crate) async fn keep_pace(&self) {
        if !self.pace.take_changed() {
            return;
        }
        let kept = Kept {
            report: self.pace.report(),
            left_alone: self.pace.left_alone(),
        };
        let stored: Result<()> = async {
            let value = serde_json::to_value(kept)?;
            self.database.set_setting(PACE_KEY.to_owned(), value).await
        }
        .await;
        if let Err(error) = stored {
            self.pace.not_kept();
            tracing::warn!(%error, "the transfer pace could not be kept");
        }
    }
}
