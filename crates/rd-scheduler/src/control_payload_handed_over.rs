//! Deleting the files of a finished torrent for the application that handed it over (RD-1780-01).
//!
//! Nobody is asked here: Sonarr or Radarr decides after its import. So this is stricter than
//! "delete files" in the interface. Only a regular file of the length the torrent's metadata names
//! goes; a link, a file of another length and a file another package has as well stay, and so does
//! everything the torrent does not list. What it cannot tell, it leaves.

use std::path::Path;

use anyhow::{Context, Result, bail};
use rd_core::{DownloadId, DownloadKind, DownloadState};
use rd_db::StoreError;
use rd_files::{ClaimedFiles, relative_path};

use super::{is_anothers, remove_empty_subfolders, resolves_inside};
use crate::SchedulerHandle;

/// Why the files are refused while the torrent is anything but over.
const REFUSAL: &str = "only a finished torrent that no longer seeds gives up its files";

impl SchedulerHandle {
    /// Deletes the files the finished torrent `id` wrote, ahead of its removal. The row stays.
    ///
    /// A file the application has moved away already is not missed. A hard link of it elsewhere
    /// keeps its data: only the name in the package folder goes.
    ///
    /// # Errors
    ///
    /// When the row is no finished torrent, something works on it, whose files lie beside it
    /// cannot be read, or a file will not go.
    pub async fn discard_handed_over(&self, id: DownloadId) -> Result<()> {
        self.while_held(id, REFUSAL, async {
            // Read under the hold: nothing starts the torrent again from here on.
            let current = self
                .database
                .get_download(id)
                .await?
                .context(StoreError::not_found("download not found"))?;
            if current.kind != DownloadKind::Torrent || current.state != DownloadState::Completed {
                bail!(StoreError::wrong_state(REFUSAL));
            }
            let Some(package) = self
                .database
                .get_package(current.package_id)
                .await?
                .filter(|package| !package.destination.is_empty())
            else {
                return Ok(());
            };
            let Some(state) = self.database.download_torrent_state(id).await? else {
                return Ok(());
            };
            let Some(metadata) = state.metadata.as_ref() else {
                return Ok(());
            };
            let folder = Path::new(&package.destination);
            // Before anything is deleted: without an answer nothing is.
            let neighbours = self.database.folder_neighbours(package.id, folder).await?;
            let mut claimed = self.database.files_of_neighbours(&neighbours).await?;
            claimed.extend(
                self.database
                    .torrent_files_of_neighbours(&neighbours)
                    .await?,
            );
            let others = ClaimedFiles::new(claimed);
            let mut removed = Vec::new();
            for file in rd_core::resolve_plan(metadata, &state.plan).files {
                let Some(relative) = relative_path(&file.path).filter(|_| file.included) else {
                    continue;
                };
                let path = folder.join(&relative);
                if resolves_inside(folder, &path).await
                    && is_as_written(&path, file.length.get()).await?
                    && !is_anothers(&others, &path).await
                {
                    super::remove_file_if_present(&path)
                        .await
                        .with_context(|| format!("remove {}", path.display()))?;
                }
                removed.push(relative);
            }
            remove_empty_subfolders(folder, &removed).await;
            anyhow::Ok(())
        })
        .await
    }
}

/// Whether a regular file of `length` bytes lies at `path`; a link is not followed.
async fn is_as_written(path: &Path, length: u64) -> Result<bool> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(found) if found.is_file() && found.len() == length => Ok(true),
        Ok(_) => {
            tracing::info!(path = %path.display(), "not the file the torrent wrote; it stays");
            Ok(false)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("inspect {}", path.display())),
    }
}

#[cfg(test)]
#[path = "control_payload_handed_over_tests.rs"]
mod tests;
