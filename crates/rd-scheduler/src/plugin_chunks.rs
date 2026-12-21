//! The chunks a file's resolver allows it (RD-1600-09).
//!
//! A plugin may cap the chunks of its files in its manifest, `max_chunks_per_file`, and that
//! number stands above the chunk setting. A hoster that limits an account's connections needs
//! no cap: the account's book shares its free connections out between the files
//! (`account_connections.rs`), and DDownload declares none.

use anyhow::Result;
use rd_core::DownloadFile;

use crate::SchedulerHandle;

impl SchedulerHandle {
    /// `budget`, held to what the resolver of `file`'s link allows; unchanged where its
    /// manifest states nothing or no resolver serves the link.
    pub(crate) async fn plugin_chunk_budget(
        &self,
        file: &DownloadFile,
        budget: usize,
    ) -> Result<usize> {
        let pin = self.database.resolver_pin(file.id).await?;
        let limit = self
            .resolvers
            .chunk_limit(&file.source, file.account_id, pin.as_ref())
            .await;
        Ok(match limit {
            Some(limit) => budget
                .min(usize::try_from(limit).unwrap_or(usize::MAX))
                .max(1),
            None => budget,
        })
    }
}
