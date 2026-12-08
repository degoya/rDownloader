//! Database facade for the account a download runs through (RD-1540-01): the one named by hand
//! and kept, and the move to another account that covers the download's hoster.

use std::collections::HashSet;

use anyhow::Result;
use rd_core::{AccountId, DownloadFile, DownloadId, Failure, Timestamp};

use crate::{Database, commands::DownloadsCommand, models::NewDownload, parse_id, writer};

impl Database {
    /// [`Self::create_download`], with the file's sources when it has a set
    /// ([`Self::create_download_with_sources`]) and, with `fixed_account`, for a download whose
    /// account the request named by hand: it keeps that account at every start instead of
    /// being given one (RD-1540-01).
    pub async fn create_download_with(
        &self,
        download: NewDownload,
        sources: Option<rd_core::SourceSet>,
        fixed_account: bool,
    ) -> Result<DownloadFile> {
        writer::request(&self.writer, |reply| DownloadsCommand::CreateDownload {
            download,
            sources: sources.map(Box::new),
            fixed_account,
            reply,
        })
        .await
    }

    /// Moves a download to `account_id` (RD-1540-01) and drops its resolver pin.
    ///
    /// `after` is the failure that ended the attempt on the former account and, when every
    /// account that covers the hoster is held, the moment the file tries again; the attempt is
    /// not counted either way. Without it the download must be waiting for its start and keeps
    /// its state. Refused (`StoreErrorKind::WrongState`) for a download whose account was named
    /// by hand.
    pub async fn switch_download_account(
        &self,
        id: DownloadId,
        account_id: AccountId,
        after: Option<(Failure, Option<Timestamp>)>,
    ) -> Result<DownloadFile> {
        writer::request(&self.writer, |reply| DownloadsCommand::SwitchAccount {
            id,
            account_id,
            after,
            reply,
        })
        .await
    }

    /// The downloads waiting for their start whose account was named by hand.
    pub async fn fixed_account_downloads(&self) -> Result<HashSet<DownloadId>> {
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM downloads WHERE account_fixed = 1 \
             AND state IN ('queued', 'retry_wait')",
        )
        .fetch_all(&self.readers)
        .await?;
        ids.iter().map(String::as_str).map(parse_id).collect()
    }

    /// Whether the download's account was named by hand.
    pub async fn download_account_fixed(&self, id: DownloadId) -> Result<bool> {
        let fixed: Option<bool> =
            sqlx::query_scalar("SELECT account_fixed FROM downloads WHERE id = ?")
                .bind(id.to_string())
                .fetch_optional(&self.readers)
                .await?;
        Ok(fixed.unwrap_or(false))
    }
}
