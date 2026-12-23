//! The narrow reads at the end of a Usenet file (RD-1630-01).
//!
//! A finished file asks whether it is its set's only one, whose file has its name, how damaged
//! the set is, and, when the set needs a folder of its own, what another package has in the old
//! one. Each answer here is one query without an article row: `Database::list_nzb_files` loads
//! every article of every file, and asked once per file that grows with the square of the NZB.

use anyhow::Result;
use rd_core::{NzbFileId, NzbImportId, NzbSegmentState, PackageId};

use crate::{Database, enum_string, parse_id};

/// What an NZB says a file weighs and how much of that no server had.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NzbFileDamage {
    pub id: NzbFileId,
    pub total_bytes: u64,
    /// The NZB weight of the articles every server refused.
    pub refused_bytes: u64,
}

impl Database {
    /// How many files an NZB import has.
    pub async fn nzb_file_count(&self, import_id: NzbImportId) -> Result<u64> {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM nzb_files WHERE import_id = ?")
            .bind(import_id.to_string())
            .fetch_one(&self.readers)
            .await?;
        Ok(u64::try_from(count)?)
    }

    /// The files of an import that have an output path on record, with it, in the NZB's order.
    pub async fn nzb_output_paths(
        &self,
        import_id: NzbImportId,
    ) -> Result<Vec<(NzbFileId, String)>> {
        sqlx::query_as::<_, (String, String)>(
            "SELECT id, output_path FROM nzb_files \
             WHERE import_id = ? AND output_path IS NOT NULL ORDER BY ordinal",
        )
        .bind(import_id.to_string())
        .fetch_all(&self.readers)
        .await?
        .into_iter()
        .map(|(id, path)| Ok((parse_id(&id)?, path)))
        .collect()
    }

    /// Weight and refused weight of every file of an import, in the NZB's order. The sum goes
    /// through `nzb_segments_state_idx`, so only refused articles are looked at.
    pub async fn nzb_file_damage(&self, import_id: NzbImportId) -> Result<Vec<NzbFileDamage>> {
        sqlx::query_as::<_, (String, i64, i64)>(
            "SELECT id, total_bytes, COALESCE((SELECT SUM(bytes) FROM nzb_segments \
             WHERE file_id = nzb_files.id AND state = ?), 0) \
             FROM nzb_files WHERE import_id = ? ORDER BY ordinal",
        )
        .bind(enum_string(NzbSegmentState::Failed)?)
        .bind(import_id.to_string())
        .fetch_all(&self.readers)
        .await?
        .into_iter()
        .map(|(id, total_bytes, refused_bytes)| {
            Ok(NzbFileDamage {
                id: parse_id(&id)?,
                total_bytes: u64::try_from(total_bytes)?,
                refused_bytes: u64::try_from(refused_bytes)?,
            })
        })
        .collect()
    }

    /// The files of other packages than `package` that have one of `names`, each as the package's
    /// destination and the name, once; a package without a destination is left out.
    pub async fn files_named_elsewhere(
        &self,
        names: &[String],
        package: PackageId,
    ) -> Result<Vec<(String, String)>> {
        Ok(sqlx::query_as(
            "SELECT DISTINCT packages.destination, downloads.file_name \
             FROM downloads JOIN packages ON packages.id = downloads.package_id \
             WHERE downloads.file_name IN (SELECT value FROM json_each(?)) \
             AND packages.id <> ? AND packages.destination <> ''",
        )
        .bind(serde_json::to_string(names)?)
        .bind(package.to_string())
        .fetch_all(&self.readers)
        .await?)
    }
}
