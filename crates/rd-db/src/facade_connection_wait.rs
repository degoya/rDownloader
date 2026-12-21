//! A download waits for a free connection of its account (RD-1600-09).

use anyhow::Result;
use rd_core::{DownloadFile, DownloadId, Failure, Timestamp};

use crate::{Database, commands::DownloadsCommand, writer};

impl Database {
    /// Puts a starting download into `retry_wait` until `until`, without counting an attempt
    /// or a limit wait: its account's connections were all held, so it never got its turn.
    pub async fn wait_for_connection(
        &self,
        id: DownloadId,
        failure: Failure,
        until: Timestamp,
    ) -> Result<DownloadFile> {
        writer::request(&self.writer, |reply| DownloadsCommand::WaitForConnection {
            id,
            failure,
            until,
            reply,
        })
        .await
    }
}
