//! Narrow reads of the LinkGrabber's links: the ones a caller names, one batch's, and those of
//! the packages on one page (RD-1560-15).
//!
//! Each reads its own rows and no others. The MCP tools used to read every link the LinkGrabber
//! holds and filter in memory -- `check_links` up to sixty times a call, once every half second
//! while it waited. Like [`Database::list_candidates`] they leave out what went to the queue, and
//! they answer in its order.

use anyhow::Result;
use rd_core::{BatchId, CandidateId, CollectorPackageId, LinkCandidate};
use sqlx::SqlitePool;

use crate::{
    Database,
    collector_store::{CANDIDATE_SELECT, CandidateRow},
};

/// The order of [`Database::list_candidates`]: the package's place, then the link's in it.
const ORDER: &str = "ORDER BY \
     COALESCE((SELECT p.position FROM collector_packages p WHERE p.id = link_candidates.package_id), 0) ASC, \
     position ASC, created_at ASC, id ASC";

impl Database {
    /// The open links among `ids`, in list order; an id that names nothing is left out.
    pub async fn candidates_by_ids(&self, ids: &[CandidateId]) -> Result<Vec<LinkCandidate>> {
        read(
            &self.readers,
            "id IN (SELECT value FROM json_each(?))",
            id_list(ids)?,
        )
        .await
    }

    /// The open links of one batch, in list order.
    pub async fn batch_candidates(&self, batch_id: BatchId) -> Result<Vec<LinkCandidate>> {
        read(&self.readers, "batch_id = ?", batch_id.to_string()).await
    }

    /// The open links of the named LinkGrabber packages, in list order.
    pub async fn candidates_of_packages(
        &self,
        package_ids: &[CollectorPackageId],
    ) -> Result<Vec<LinkCandidate>> {
        read(
            &self.readers,
            "package_id IN (SELECT value FROM json_each(?))",
            id_list(package_ids)?,
        )
        .await
    }
}

/// The ids as the JSON array `json_each` walks.
fn id_list<T: ToString>(ids: &[T]) -> Result<String> {
    Ok(serde_json::to_string(
        &ids.iter().map(ToString::to_string).collect::<Vec<_>>(),
    )?)
}

/// The open links one condition with one bound value selects.
async fn read(
    pool: &SqlitePool,
    condition: &'static str,
    value: String,
) -> Result<Vec<LinkCandidate>> {
    sqlx::query_as::<_, CandidateRow>(sqlx::AssertSqlSafe(format!(
        "{CANDIDATE_SELECT} WHERE state != 'enqueued' AND {condition} {ORDER}"
    )))
    .bind(value)
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(TryInto::try_into)
    .collect()
}
