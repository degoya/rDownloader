//! What a queue row's own actions need of the rows around it (RD-1630-01), in one narrow query
//! each: the other files of its folder, and its category's seeding override. Both used to read
//! every package, and then more, for a single row.

use anyhow::{Context, Result};
use rd_core::{DownloadId, DownloadState, SeedingPolicyOverride};

use crate::{Database, json_column::lenient};

/// Another file that downloads into the same folder.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FolderFile {
    pub file_name: String,
    pub state: DownloadState,
}

impl Database {
    /// Every file but `except` whose package downloads to `destination`, in no particular order.
    pub async fn folder_files(
        &self,
        destination: &str,
        except: DownloadId,
    ) -> Result<Vec<FolderFile>> {
        sqlx::query_as::<_, (String, String)>(
            "SELECT downloads.file_name, downloads.state \
             FROM downloads JOIN packages ON packages.id = downloads.package_id \
             WHERE packages.destination = ? AND downloads.id != ?",
        )
        .bind(destination)
        .bind(except.to_string())
        .fetch_all(&self.readers)
        .await?
        .into_iter()
        .map(|(file_name, state)| {
            Ok(FolderFile {
                file_name,
                state: state.parse().context("parse download state")?,
            })
        })
        .collect()
    }

    /// The seeding override of the category the row's package belongs to; `None` without a
    /// category or an override. An unreadable one reads as none, as the category list reads it.
    pub async fn category_seeding_of(
        &self,
        id: DownloadId,
    ) -> Result<Option<SeedingPolicyOverride>> {
        let row = sqlx::query_as::<_, (String, Option<String>)>(
            "SELECT categories.id, categories.seeding_json FROM downloads \
             JOIN packages ON packages.id = downloads.package_id \
             JOIN categories ON categories.id = packages.category_id \
             WHERE downloads.id = ?",
        )
        .bind(id.to_string())
        .fetch_optional(&self.readers)
        .await?;
        Ok(row.and_then(|(category, seeding)| {
            lenient(
                serde_json::from_str(seeding.as_deref()?),
                "categories",
                "seeding_json",
                category,
            )
        }))
    }
}
