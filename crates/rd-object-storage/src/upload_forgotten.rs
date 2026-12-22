//! A multipart upload the service no longer knows (RD-1620-17).
//!
//! A bucket's lifecycle rule removes unfinished uploads, and a completed one is gone as well:
//! when the answer to the completion was lost, the service has the object and answers the next
//! try with "no such upload". The record outlived both, and every retry failed on it until the
//! weekly sweep. Now the finished object is looked for once; without one the record goes and the
//! file is sent anew in the same run.

use anyhow::Result;
use object_store::path::Path;
use rd_core::{SignedDuration, Timestamp};
use rd_db::ObjectUpload as UploadRecord;
use tokio_util::sync::CancellationToken;

use super::{FileOutcome, FileUpload};
use crate::{head, listing::instant};

/// How much older than the record an object may be and still count as this upload's.
///
/// S3 dates a multipart object at the start of its upload, by its own clock, and the record is
/// written right after that start. Kept short on purpose: an object wrongly taken for another
/// one costs a second upload, another one wrongly taken for this upload costs the local file.
const CLOCK_DIFFERENCE: SignedDuration = SignedDuration::from_secs(60);

/// How sending a multipart upload ended.
pub(super) enum Sent {
    Ended(FileOutcome),
    Forgotten(Forgotten),
}

/// The service answered that it does not know the upload.
pub(super) struct Forgotten {
    error: object_store::Error,
    /// Whether every part was confirmed and the completion was what it answered to. Before
    /// that no object can have come of this upload.
    completing: bool,
}

impl FileUpload<'_> {
    /// Tells an upload that is gone from every other refusal of a part or a completion.
    pub(super) fn unsent(&self, error: object_store::Error, completing: bool) -> Sent {
        if matches!(error, object_store::Error::NotFound { .. }) {
            Sent::Forgotten(Forgotten { error, completing })
        } else {
            Sent::Ended(self.refused(&error))
        }
    }

    /// Finishes with the object a forgotten upload left, or sends the file anew.
    pub(super) async fn settle_forgotten(
        &self,
        location: &Path,
        record: UploadRecord,
        forgotten: &Forgotten,
        stop: &CancellationToken,
        progress: &(dyn Fn(u64) + Sync),
    ) -> Result<FileOutcome> {
        if self.already_complete(location, &record, forgotten).await {
            self.service
                .database()
                .complete_object_upload(record.id)
                .await?;
            return Ok(FileOutcome::Uploaded);
        }
        tracing::warn!(
            error = %forgotten.error,
            "the service no longer knows this multipart upload; it begins again"
        );
        self.abandon(location, &record).await?;
        let record = match self
            .begin(location, record.local_modified, record.part_size)
            .await?
        {
            Ok(record) => record,
            Err(refused) => return Ok(refused),
        };
        // Once in a run: a service that forgets an upload it has just begun would be sent the
        // whole file over and over.
        match self.send(location, &record, stop, progress).await? {
            Sent::Ended(outcome) => Ok(outcome),
            Sent::Forgotten(forgotten) => Ok(self.refused(&forgotten.error)),
        }
    }

    /// Whether the forgotten upload had been completed: the object is there, has the local
    /// size and is not older than the upload.
    async fn already_complete(
        &self,
        location: &Path,
        record: &UploadRecord,
        forgotten: &Forgotten,
    ) -> bool {
        if !forgotten.completing {
            return false;
        }
        match head(self.store, location).await {
            Ok(meta) => {
                meta.size == self.size
                    && is_from_upload(record.created_at, instant(meta.last_modified))
            }
            Err(_) => false,
        }
    }
}

/// Whether an object modified at `modified` can come from an upload begun at `begun`.
fn is_from_upload(begun: Timestamp, modified: Timestamp) -> bool {
    modified >= begun.saturating_sub(CLOCK_DIFFERENCE)
}

#[cfg(test)]
mod tests {
    use super::{CLOCK_DIFFERENCE, is_from_upload};
    use rd_core::{SignedDuration, Timestamp};

    #[test]
    fn an_object_older_than_the_upload_is_not_its_result() {
        let begun = Timestamp::from_unix_seconds(1_800_000_000).expect("a time");
        let second = SignedDuration::from_secs(1);
        assert!(is_from_upload(begun, begun));
        assert!(is_from_upload(
            begun,
            begun.saturating_add(CLOCK_DIFFERENCE)
        ));
        assert!(is_from_upload(
            begun,
            begun.saturating_sub(CLOCK_DIFFERENCE)
        ));
        assert!(!is_from_upload(
            begun,
            begun
                .saturating_sub(CLOCK_DIFFERENCE)
                .saturating_sub(second)
        ));
    }
}
