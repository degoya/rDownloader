//! What a start does with the vault when its database is not the one the vault belongs to
//! (RD-1640-13).
//!
//! The sweep at start (`rd_db`, DB-03) removes every vault entry the database does not name. An
//! empty database names none, so a start that had to create its database would empty the vault
//! of the installation whose database went missing. Such a start leaves [`KEPT_FILE`] in the data
//! directory *before* it creates the database, and no start sweeps while the file is there: the
//! next one finds a database, and it is as empty. Every command
//! that creates a missing database does the same. With an empty vault there is nothing to keep,
//! and the start takes the file away again. An update that could not be taken back holds
//! the sweep as well: its journal says that the database here may not be the one that counts.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use rd_db::Database;
use rd_update::install::Journal;

use crate::auth_cli::data_directory_of;

/// Below the data directory: the vault is not swept while this is there.
const KEPT_FILE: &str = "vault-kept.txt";

const KEPT_TEXT: &str = "rDownloader found no database here and created a new one. While this file is here, stored\n\
     credentials the database does not name are kept in the folder \"secrets\". Delete the file\n\
     once you do not need them any more; the next start then removes them.\n";

/// Before a database opens that is created when it is missing, once everything that could put one
/// in place has run.
///
/// # Errors
///
/// When there is no database because an update could not be taken back: an empty one in its place
/// would look like a lost installation, and the files to recover from are all there. Also when
/// the note that keeps the vault cannot be written.
pub(crate) fn before_open(database: &Path) -> Result<()> {
    // A file without a byte is what a start stopped while creating it leaves: SQLite makes a new
    // database of it.
    match std::fs::metadata(database) {
        Ok(metadata) if metadata.len() > 0 => return Ok(()),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("look for {}", database.display()));
        }
    }
    let data = data_directory_of(database);
    if let Some(journal) = failed_roll_back(&data)?
        // Another database in the same folder is no part of that update.
        && journal.plan.database.file_name() == database.file_name()
    {
        let copy = journal.plan.database_copy.as_ref().map_or_else(
            || "none was recorded".to_owned(),
            |copy| copy.display().to_string(),
        );
        bail!(
            "there is no database at {}, because the last update could not be taken back; no \
             empty one is created in its place. The copy from before the update: {copy}. The \
             database the new version used, if it was moved: {}. Copy one of them to {} (the \
             second with its -wal and -shm files) and start again; the steps are in \
             docs/development.md, \"Self-update\". To start with an empty database instead, \
             delete {}",
            database.display(),
            rd_update::install::update_dir(&data)
                .join("replaced-database")
                .display(),
            database.display(),
            Journal::path(&data).display(),
        );
    }
    if !data.join("secrets").is_dir() {
        return Ok(());
    }
    let kept = data.join(KEPT_FILE);
    rd_files::durable::write_atomically(&kept, KEPT_TEXT.as_bytes(), Duration::ZERO)
}

/// Removes the vault entries nothing names any more, left by a stop between a value and its row
/// (DB-03), unless the database here may not be the one the vault belongs to.
pub(crate) async fn sweep(
    database: &Database,
    secrets: &rd_secrets::SecretStore,
    database_path: &Path,
) {
    let data = data_directory_of(database_path);
    let kept = data.join(KEPT_FILE);
    if rd_files::durable::exists(&kept) {
        match secrets.stored_references().await {
            // A first start: nothing to keep, now or later.
            Ok(stored) if stored.is_empty() => {
                if let Err(error) = rd_files::durable::remove_any(&kept) {
                    tracing::warn!(
                        error = format!("{error:#}"),
                        "the vault is not swept until this file is removed"
                    );
                }
            }
            _ => tracing::warn!(
                file = %kept.display(),
                "the vault was not swept: the database was missing and a new one was created, so \
                 stored credentials it does not name are kept; delete the file once they are not \
                 needed any more"
            ),
        }
        return;
    }
    // A journal that cannot be read may be such a one.
    if !matches!(failed_roll_back(&data), Ok(None)) {
        tracing::warn!(
            journal = %Journal::path(&data).display(),
            "the vault was not swept: the last update could not be taken back, so the database \
             may not be the one the stored credentials belong to"
        );
        return;
    }
    match database.sweep_vault().await {
        Ok(0) => {}
        Ok(removed) => tracing::info!(removed, "orphaned vault entries removed"),
        Err(error) => {
            tracing::warn!(%error, "the vault was not swept; the next start tries again");
        }
    }
}

/// The journal of the last update when taking it back failed.
fn failed_roll_back(data: &Path) -> Result<Option<Journal>> {
    Ok(Journal::read(data)?
        .filter(|journal| journal.reason.as_deref() == Some("update.rollback_failed")))
}
