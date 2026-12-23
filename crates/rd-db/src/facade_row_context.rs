//! What a queue row's own actions need of the rows around it (RD-1630-01), in one narrow query
//! each: the other files of its folder, the files other rows are at work on (RD-1640-07), and its
//! category's seeding override. Each used to read every package, and then more, for a single row.

use anyhow::{Context, Result};
use rd_core::{DownloadId, DownloadState, SeedingPolicyOverride};

use crate::{Database, download_figures::id_list, json_column::lenient};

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

    /// Where the files lie that a download other than `except` is writing, reading or serving:
    /// the package's destination and the name of every row whose state holds its file
    /// ([`DownloadState::holds_the_file`]) and of the rows `running` names, whatever theirs is.
    /// Through the state index and the ids, so a long list costs what a short one does.
    pub async fn held_files(
        &self,
        running: &[DownloadId],
        except: Option<DownloadId>,
    ) -> Result<Vec<(String, String)>> {
        let holding: Vec<String> = DownloadState::ALL
            .iter()
            .filter(|state| state.holds_the_file())
            .map(ToString::to_string)
            .collect();
        Ok(sqlx::query_as(
            "SELECT packages.destination, downloads.file_name \
             FROM downloads JOIN packages ON packages.id = downloads.package_id \
             WHERE (downloads.state IN (SELECT value FROM json_each(?)) \
             OR downloads.id IN (SELECT value FROM json_each(?))) \
             AND downloads.id != ? AND downloads.file_name != ''",
        )
        .bind(serde_json::to_string(&holding)?)
        .bind(id_list(running)?)
        .bind(except.map(|id| id.to_string()).unwrap_or_default())
        .fetch_all(&self.readers)
        .await?)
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
