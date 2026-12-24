//! The rclone remote as a backup destination (RD-160-02).

use std::{
    path::Path,
    sync::{Mutex, PoisonError},
};

use async_trait::async_trait;
use rd_extract::{RcloneFailure, RcloneRemote};

use super::{RCLONE_KIND, from_rclone};
use crate::destination::{
    BackupDestination, DestinationError, ListedArchive, StoredBackup, check_archive_name,
    is_archive_name,
};

/// An rclone remote folder.
pub struct RcloneDestination {
    remote: RcloneRemote,
    /// The archive this destination uploaded and began to rename to its final name. Only a file
    /// under that name can be this run's own when a later attempt finds it (RD-1650-19).
    renamed: Mutex<Option<String>>,
}

impl RcloneDestination {
    /// A destination on an rclone remote already located.
    #[must_use]
    pub const fn new(remote: RcloneRemote) -> Self {
        Self {
            remote,
            renamed: Mutex::new(None),
        }
    }

    /// Whether `found`, a file already under the archive's name, is the archive an earlier
    /// attempt of this run put there: that attempt got as far as the rename, the size is the
    /// archive's, and so is the checksum if the remote gives one.
    async fn is_own(
        &self,
        archive: &Path,
        found: &ListedArchive,
        expected: u64,
    ) -> Result<bool, DestinationError> {
        let renamed = self
            .renamed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_deref()
            == Some(found.name.as_str());
        if !renamed || found.size != expected {
            return Ok(false);
        }
        let checksums =
            self.remote
                .checksums(&found.name)
                .await
                .map_err(|failure| match failure {
                    // Listed a moment ago and gone now: the next attempt starts over.
                    RcloneFailure::NotFound => DestinationError::Failed(failure.to_string()),
                    failure => from_rclone(failure, &found.name),
                })?;
        let Some(theirs) = checksums.first() else {
            return Ok(true);
        };
        let ours = rd_files::compute_checksum(archive, theirs.algorithm)
            .await
            .map_err(|error| DestinationError::Failed(format!("{error:#}")))?;
        Ok(ours.value == theirs.value)
    }

    fn stored(&self, name: &str) -> StoredBackup {
        StoredBackup {
            location: rd_core::redact_remote(&self.remote.path_of(name)),
        }
    }
}

#[async_trait]
impl BackupDestination for RcloneDestination {
    fn kind(&self) -> &'static str {
        RCLONE_KIND
    }

    fn describe(&self) -> String {
        rd_core::redact_remote(self.remote.remote())
    }

    async fn store(&self, archive: &Path, name: &str) -> Result<StoredBackup, DestinationError> {
        check_archive_name(name)?;
        let expected = tokio::fs::metadata(archive)
            .await
            .map_err(|error| DestinationError::Failed(error.to_string()))?
            .len();
        // Up under a temporary name that is no archive name, then renamed: a remote that
        // writes in place (a local or SFTP backend) never shows a half archive under the
        // final name, and `list` never shows the temporary one.
        let temporary = format!("{name}.partial");
        let listed = self.list().await?;
        if let Some(found) = listed.iter().find(|listed| listed.name == name) {
            if !self.is_own(archive, found, expected).await? {
                return Err(DestinationError::NameTaken(name.to_owned()));
            }
            // A backend without a rename copies and deletes; the second half may be missing.
            let _ = self.remote.delete(&temporary).await;
            return Ok(self.stored(name));
        }
        if let Err(failure) = self.remote.upload(archive, &temporary).await {
            let _ = self.remote.delete(&temporary).await;
            return Err(from_rclone(failure, name));
        }
        // Noted before the rename: one that fails may have happened all the same.
        *self.renamed.lock().unwrap_or_else(PoisonError::into_inner) = Some(name.to_owned());
        self.remote
            .rename(&temporary, name)
            .await
            .map_err(|failure| from_rclone(failure, name))?;
        // The commit's check: the remote has to report the local size.
        let listed = self.list().await?;
        match listed.iter().find(|listed| listed.name == name) {
            Some(found) if found.size == expected => Ok(self.stored(name)),
            Some(found) => Err(DestinationError::Failed(format!(
                "the remote holds {} bytes of a {expected}-byte archive",
                found.size
            ))),
            None => Err(DestinationError::Failed(
                "the archive is not at the remote after the upload".to_owned(),
            )),
        }
    }

    async fn list(&self) -> Result<Vec<ListedArchive>, DestinationError> {
        let entries = self
            .remote
            .list()
            .await
            .map_err(|failure| from_rclone(failure, ""))?;
        Ok(entries
            .into_iter()
            .filter(|entry| is_archive_name(&entry.name))
            .map(|entry| ListedArchive {
                name: entry.name,
                size: entry.size,
            })
            .collect())
    }

    async fn fetch(&self, name: &str, into: &Path) -> Result<u64, DestinationError> {
        check_archive_name(name)?;
        self.remote
            .download(name, into)
            .await
            .map_err(|failure| from_rclone(failure, name))?;
        tokio::fs::metadata(into)
            .await
            .map(|metadata| metadata.len())
            .map_err(|error| DestinationError::Failed(error.to_string()))
    }

    async fn remove(&self, name: &str) -> Result<(), DestinationError> {
        check_archive_name(name)?;
        self.remote
            .delete(name)
            .await
            .map_err(|failure| from_rclone(failure, name))
    }
}
