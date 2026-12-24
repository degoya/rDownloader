//! What this start tells the updater or the relauncher that waits for it (RD-1650-26,
//! `rd_update::install::progress`). Without one, every call here does nothing.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use anyhow::Result;
use rd_db::Database;
use rd_update::install::progress::StartReport;

/// One per process, as a process starts once.
static REPORT: OnceLock<Option<Arc<StartReport>>> = OnceLock::new();

/// Finds out whether somebody waits for the start on `database`.
pub(crate) fn begin(database: &Path) {
    let data = crate::auth_cli::data_directory_of(database);
    REPORT.get_or_init(|| StartReport::begin(&data).map(Arc::new));
}

fn report() -> Option<&'static Arc<StartReport>> {
    REPORT.get().and_then(Option::as_ref)
}

/// A step of the start is done.
pub(crate) fn step() {
    if let Some(report) = report() {
        report.step();
    }
}

/// [`Database::open`]; its migrations are the long part of a start after an update, so they
/// report from within.
pub(crate) async fn open_database(path: &Path) -> Result<Database> {
    match report().cloned() {
        Some(report) => Database::open_reporting(path, Arc::new(move || report.step())).await,
        None => Database::open(path).await,
    }
}
