//! The narrow reads of the scheduler's dispatch pass and its download window (RD-1560-20).
//!
//! The pass used to read every package, finished ones and their `enrichment_json` included, and
//! then most often every category, to learn a few packages' "not before", destination and window;
//! the window's supervision read every package too and then each held or running file whole, one
//! query per file. Each read here is one query, however many packages or files it names, and
//! returns only the columns its caller decides on.

use anyhow::{Context, Result};
use rd_core::{
    ByteCount, DownloadFile, DownloadId, DownloadKind, DownloadState, DownloadWindow, PackageId,
    Timestamp,
};
use sqlx::FromRow;
use url::Url;

use crate::{
    Database, download_figures::id_list, json_column::lenient, models, models::i64_to_bytes,
    parse_id,
};

/// What holds a package's waiting files back, or sends them to a storage root: its "not before",
/// its destination and the download window that applies to it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageGate {
    pub id: PackageId,
    /// The directory its files download to; empty when it has none of its own.
    pub destination: String,
    pub start_after: Option<Timestamp>,
    /// The package's own window, otherwise its category's (`DownloadWindow::effective`).
    pub download_window: Option<DownloadWindow>,
}

/// What the download window's supervision needs of a file it holds or that runs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WindowFile {
    pub id: DownloadId,
    pub package_id: PackageId,
    pub kind: DownloadKind,
    pub state: DownloadState,
    pub total_bytes: Option<ByteCount>,
    pub source: Url,
}

#[derive(FromRow)]
struct PackageGateRow {
    id: String,
    destination: String,
    start_after: Option<Timestamp>,
    download_window_json: Option<String>,
    category_id: Option<String>,
    category_window_json: Option<String>,
}

#[derive(FromRow)]
struct WindowFileRow {
    id: String,
    package_id: String,
    kind: String,
    state: String,
    total_bytes: Option<i64>,
    source_url: String,
}

impl Database {
    /// The gates of the packages `ids` names, in one query with their categories' windows; an id
    /// without a row is left out.
    pub async fn package_gates(&self, ids: &[PackageId]) -> Result<Vec<PackageGate>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        sqlx::query_as::<_, PackageGateRow>(
            "SELECT packages.id, packages.destination, packages.start_after, \
             packages.download_window_json, packages.category_id, \
             categories.download_window_json AS category_window_json \
             FROM packages LEFT JOIN categories ON categories.id = packages.category_id \
             WHERE packages.id IN (SELECT value FROM json_each(?))",
        )
        .bind(id_list(ids)?)
        .fetch_all(&self.readers)
        .await?
        .into_iter()
        .map(PackageGate::try_from)
        .collect()
    }

    /// The files `ids` names as the download window looks at them, in one query; an id without
    /// a row is left out.
    pub async fn window_files(&self, ids: &[DownloadId]) -> Result<Vec<WindowFile>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        sqlx::query_as::<_, WindowFileRow>(
            "SELECT id, package_id, kind, state, total_bytes, source_url FROM downloads \
             WHERE id IN (SELECT value FROM json_each(?))",
        )
        .bind(id_list(ids)?)
        .fetch_all(&self.readers)
        .await?
        .into_iter()
        .map(WindowFile::try_from)
        .collect()
    }

    /// The `queued` and `retry_wait` rows of `kinds` only, in queue order: what a dispatch pass
    /// may still start while every counted place is taken. None for no kinds, without a query.
    pub async fn startable_downloads_of_kinds(
        &self,
        kinds: &[DownloadKind],
    ) -> Result<Vec<DownloadFile>> {
        if kinds.is_empty() {
            return Ok(Vec::new());
        }
        models::startable_downloads_of_kinds(&self.readers, kinds).await
    }
}

impl TryFrom<PackageGateRow> for PackageGate {
    type Error = anyhow::Error;

    fn try_from(row: PackageGateRow) -> Result<Self> {
        // Read the way the package and category rows read them: a malformed window follows the
        // category, a malformed category window leaves the package to the schedule (RD-1240-30).
        let window = |value: Option<&str>, table: &str, id: &str| {
            value.and_then(|text| {
                lenient(
                    serde_json::from_str::<DownloadWindow>(text),
                    table,
                    "download_window_json",
                    id,
                )
            })
        };
        let own = window(row.download_window_json.as_deref(), "packages", &row.id);
        let category = window(
            row.category_window_json.as_deref(),
            "categories",
            row.category_id.as_deref().unwrap_or_default(),
        );
        let download_window = DownloadWindow::effective(own.as_ref(), category.as_ref()).cloned();
        Ok(Self {
            id: parse_id(&row.id)?,
            destination: row.destination,
            start_after: row.start_after,
            download_window,
        })
    }
}

impl TryFrom<WindowFileRow> for WindowFile {
    type Error = anyhow::Error;

    fn try_from(row: WindowFileRow) -> Result<Self> {
        Ok(Self {
            id: parse_id(&row.id)?,
            package_id: parse_id(&row.package_id)?,
            kind: models::parse_kind(&row.kind),
            state: row.state.parse().context("parse download state")?,
            total_bytes: row.total_bytes.map(i64_to_bytes).transpose()?,
            source: Url::parse(&row.source_url)?,
        })
    }
}
