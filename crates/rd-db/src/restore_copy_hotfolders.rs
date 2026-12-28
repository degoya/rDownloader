//! The hot folders of a copy, for the restore that leaves out the ones watching a folder twice
//! (RD-1720-03).

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Context, Result};
use sqlx::Connection as _;

use super::{open_read_only, open_writable};

/// A hot folder this machine watches itself.
#[derive(Clone, Debug)]
pub struct WatchedFolder {
    /// The key [`super::CopyUpdate`] names it by.
    pub rowid: String,
    pub name: String,
    pub path: String,
}

/// The hot folders the service watches, by name; a capture agent's are none of its paths.
///
/// # Errors
///
/// When the copy cannot be read.
pub async fn watched_folders(copy: &Path) -> Result<Vec<WatchedFolder>> {
    let mut connection = open_read_only(copy).await?;
    let rows: Result<Vec<(i64, String, String, String)>> =
        sqlx::query_as("SELECT rowid, name, path, executor_json FROM hotfolders ORDER BY name, id")
            .fetch_all(&mut connection)
            .await
            .context("read the hot folders of the copy");
    crate::helpers::close_quietly(connection).await;
    Ok(rows?
        .into_iter()
        .filter(|(_, _, _, executor)| {
            matches!(
                serde_json::from_str(executor),
                Ok(rd_core::HotFolderExecutor::Daemon)
            )
        })
        .map(|(rowid, name, path, _)| WatchedFolder {
            rowid: rowid.to_string(),
            name,
            path,
        })
        .collect())
}

/// Removes these hot folders from the copy, all or none.
///
/// # Errors
///
/// When the copy cannot be written.
pub async fn delete_hotfolders(copy: &Path, rowids: &BTreeSet<String>) -> Result<()> {
    let mut connection = open_writable(copy).await?;
    let mut transaction = connection.begin().await?;
    for rowid in rowids {
        sqlx::query("DELETE FROM hotfolders WHERE rowid = CAST(? AS INTEGER)")
            .bind(rowid)
            .execute(&mut *transaction)
            .await
            .context("remove a repeated hot folder")?;
    }
    transaction.commit().await?;
    crate::helpers::close_quietly(connection).await;
    Ok(())
}
