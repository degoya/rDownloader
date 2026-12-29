//! How often a hoster refused a download's own requests (RD-1730-10): `downloads.refused_tries`,
//! counted for every hoster and read for the ones that ask programs to stop after a few tries.
//!
//! The count rises in the same write that records the failure, starts anew after real progress
//! (RD-1650-18), and is zero again once a person or the automatic retry starts the download anew.

use anyhow::Result;
use rd_core::{DownloadFile, Failure, FailureKind};
use sqlx::{SqliteConnection, SqlitePool};

use crate::Database;

/// The hoster that refused `file` with `failure`, when the request went to that hoster itself:
/// without an account, or through the hoster's own. Through another service, a refusal is that
/// service's. A limit of the internet address is the usual wait between two downloads without an account.
fn refusing_hoster(
    file: &DownloadFile,
    provider: Option<&str>,
    failure: &Failure,
) -> Option<String> {
    if matches!(failure.category, FailureKind::IpBlocked { .. }) {
        return None;
    }
    rd_core::hoster_slug(&file.source)
        .filter(|hoster| file.account_id.is_none() || provider == Some(hoster.as_str()))
        .filter(|hoster| rd_core::refused_by_hoster(hoster, failure))
}

const PROVIDER: &str = "SELECT provider FROM accounts WHERE id = ?";

/// Whether `failure` is one more refusal by the hoster of `file`.
pub(crate) async fn is_refusal(
    connection: &mut SqliteConnection,
    file: &DownloadFile,
    failure: &Failure,
) -> Result<bool> {
    let provider: Option<String> = match file.account_id {
        Some(account) => {
            sqlx::query_scalar(PROVIDER)
                .bind(account.to_string())
                .fetch_optional(connection)
                .await?
        }
        None => None,
    };
    Ok(refusing_hoster(file, provider.as_deref(), failure).is_some())
}

async fn refusals_with(
    pool: &SqlitePool,
    file: &DownloadFile,
    failure: &Failure,
) -> Result<Option<(String, u32)>> {
    let provider: Option<String> = match file.account_id {
        Some(account) => {
            sqlx::query_scalar(PROVIDER)
                .bind(account.to_string())
                .fetch_optional(pool)
                .await?
        }
        None => None,
    };
    let Some(hoster) = refusing_hoster(file, provider.as_deref(), failure) else {
        return Ok(None);
    };
    let before = crate::auto_retry_store::refused_tries(pool, file.id).await?;
    Ok(Some((hoster, before.saturating_add(1))))
}

impl Database {
    /// The hoster that refused `file` with `failure` and how often in a row it has now, this
    /// refusal included; `None` when the failure is none of the hoster's own refusals.
    pub async fn hoster_refusals(
        &self,
        file: &DownloadFile,
        failure: &Failure,
    ) -> Result<Option<(String, u32)>> {
        refusals_with(&self.readers, file, failure).await
    }
}
