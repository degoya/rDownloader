//! The queue's figures: state and bytes of every row, without the rows (RD-1480-19).
//!
//! `Database::list_downloads` joins the packages, orders the result and decodes every column,
//! JSON blobs included. The rates, the queue summary, the tray's figures and the power
//! supervisor need four columns of it, and three of the four ask every few seconds at most.
//! The scheduler's supervision steps ask for the figures of a few rows, one query each step
//! however many rows it names (RD-1560-20).

use std::collections::HashSet;

use anyhow::{Context, Result};
use rd_core::{DownloadFigures, DownloadId, DownloadState, PackageId};

use crate::{Database, models::i64_to_bytes, parse_id};

/// One row of the figures as SQLite returns it.
type FiguresRow = (String, String, Option<i64>, i64);

/// One file as the queue's overview counts it: its figures, and what decides whether its bytes
/// are wanted at all.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueRow {
    pub figures: DownloadFigures,
    pub package_id: PackageId,
    /// PAR2 repair data rather than payload.
    pub recovery: bool,
    /// The links that bring the same file share one.
    pub mirror_group: Option<String>,
}

/// A [`QueueRow`] as SQLite returns it.
type OverviewRow = (
    String,
    String,
    Option<i64>,
    i64,
    String,
    bool,
    Option<String>,
);

impl Database {
    /// Every download with its package, for figures that count packages; in no particular order.
    pub async fn queue_rows(&self) -> Result<Vec<QueueRow>> {
        sqlx::query_as::<_, OverviewRow>(
            "SELECT id, state, total_bytes, committed_bytes, package_id, recovery, mirror_group \
             FROM downloads",
        )
        .fetch_all(&self.readers)
        .await?
        .into_iter()
        .map(
            |(id, state, total, committed, package_id, recovery, mirror_group)| {
                Ok(QueueRow {
                    figures: figures((id, state, total, committed))?,
                    package_id: parse_id(&package_id)?,
                    recovery,
                    mirror_group,
                })
            },
        )
        .collect()
    }

    /// State and bytes of every download, in no particular order.
    pub async fn download_figures(&self) -> Result<Vec<DownloadFigures>> {
        sqlx::query_as::<_, FiguresRow>(
            "SELECT id, state, total_bytes, committed_bytes FROM downloads",
        )
        .fetch_all(&self.readers)
        .await?
        .into_iter()
        .map(figures)
        .collect()
    }

    /// State and bytes of the downloads `ids` names, in one query; an id without a row is left
    /// out. The rate sampling asks for the running files every second (RD-1560-20).
    pub async fn download_figures_of(&self, ids: &[DownloadId]) -> Result<Vec<DownloadFigures>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        sqlx::query_as::<_, FiguresRow>(
            "SELECT id, state, total_bytes, committed_bytes FROM downloads \
             WHERE id IN (SELECT value FROM json_each(?))",
        )
        .bind(id_list(ids)?)
        .fetch_all(&self.readers)
        .await?
        .into_iter()
        .map(figures)
        .collect()
    }

    /// State and bytes of the downloads in `states` whose package downloads to one of
    /// `destinations`, in one query joined over the package's destination (RD-1560-20): what a
    /// storage root's supervision acts on, where it used to read every package and then each
    /// package's files.
    pub async fn download_figures_at(
        &self,
        destinations: &[String],
        states: &[DownloadState],
    ) -> Result<Vec<DownloadFigures>> {
        if destinations.is_empty() || states.is_empty() {
            return Ok(Vec::new());
        }
        let states: Vec<String> = states.iter().map(ToString::to_string).collect();
        sqlx::query_as::<_, FiguresRow>(
            "SELECT downloads.id, downloads.state, downloads.total_bytes, \
             downloads.committed_bytes \
             FROM downloads JOIN packages ON packages.id = downloads.package_id \
             WHERE packages.destination IN (SELECT value FROM json_each(?)) \
             AND downloads.state IN (SELECT value FROM json_each(?))",
        )
        .bind(serde_json::to_string(destinations)?)
        .bind(serde_json::to_string(&states)?)
        .fetch_all(&self.readers)
        .await?
        .into_iter()
        .map(figures)
        .collect()
    }

    /// Those of the named packages that have a completed file (RD-1650-16). The `+` keeps SQLite
    /// off the index over the state, which would walk every completed file of the queue.
    pub async fn packages_with_completed(&self, ids: &[PackageId]) -> Result<HashSet<PackageId>> {
        sqlx::query_scalar::<_, String>(
            "SELECT DISTINCT package_id FROM downloads \
             WHERE package_id IN (SELECT value FROM json_each(?)) AND +state = ?",
        )
        .bind(id_list(ids)?)
        .bind(DownloadState::Completed.to_string())
        .fetch_all(&self.readers)
        .await?
        .iter()
        .map(|id| parse_id(id))
        .collect()
    }

    /// Every destination a package downloads to, each once, without the packages: the storage
    /// supervision maps these onto its roots (RD-1560-20).
    pub async fn package_destination_list(&self) -> Result<Vec<String>> {
        Ok(sqlx::query_scalar::<_, String>(
            "SELECT DISTINCT destination FROM packages WHERE destination != ''",
        )
        .fetch_all(&self.readers)
        .await?)
    }
}

/// The ids as the JSON array `json_each` takes.
pub(crate) fn id_list<T: ToString>(ids: &[T]) -> Result<String> {
    let ids: Vec<String> = ids.iter().map(ToString::to_string).collect();
    Ok(serde_json::to_string(&ids)?)
}

fn figures((id, state, total_bytes, committed_bytes): FiguresRow) -> Result<DownloadFigures> {
    Ok(DownloadFigures {
        id: parse_id(&id)?,
        state: state.parse().context("parse download state")?,
        total_bytes: total_bytes.map(i64_to_bytes).transpose()?,
        committed_bytes: i64_to_bytes(committed_bytes)?,
    })
}
