//! A download waits without an attempt being counted (RD-1600-09, RD-1630-04).

use anyhow::Result;
use rd_core::{DownloadFile, DownloadId, Failure, Timestamp};

use crate::{Database, commands::DownloadsCommand, writer};

impl Database {
    /// Puts a download into `retry_wait` until `until`, without counting an attempt or a limit
    /// wait: its account's connections were all held, or the drive of its folder is missing, so
    /// it never got its turn. Refused for a row nobody works on that is not startable either.
    pub async fn wait_uncounted(
        &self,
        id: DownloadId,
        failure: Failure,
        until: Timestamp,
    ) -> Result<DownloadFile> {
        writer::request(&self.writer, |reply| DownloadsCommand::WaitUncounted {
            id,
            failure,
            until,
            reply,
        })
        .await
    }
}
