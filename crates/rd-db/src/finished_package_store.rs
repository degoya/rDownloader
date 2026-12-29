//! Removing a finished package the moment nothing is left to do for it (RD-1730-05).
//!
//! A package that waits an hour before it goes has long been through everything that follows its
//! downloads. One that goes at once has not, so the question is asked of the store, and in the
//! transaction that deletes the rows: nothing can be queued for the package between the answer
//! and the removal, because every write goes through the one writer.
//!
//! Two things are known to the running process only and are the caller's: a pipeline that was
//! asked for and has not begun (`rd_extract`), and events nobody has turned into work yet.

use std::fmt;

use anyhow::Result;
use rd_core::{DownloadId, DownloadState, PackageId, PackageState, Timestamp};
use sqlx::{Connection, SqliteConnection};
use tokio::sync::watch;

use crate::{
    Database,
    commands::PackagesCommand,
    writer::{self, Writer, insert_event, rows_event},
    writer_jobs::remove_package_if_empty,
};

/// What keeps a finished package on the list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageHold {
    /// It is gone, not completed, or was completed anew since the caller looked.
    NotFinished,
    /// Its archives wait for the unpack program (RD-1650-25).
    NotUnpacked,
    /// A file waits, is paused, runs or seeds.
    Files,
    /// A file did not succeed, and such packages are kept.
    Failed,
    /// The automatic retry takes a failed file up again.
    Retry,
    /// A file waits for an answer about its name.
    Question,
    /// A post-processing step waits or runs: verify, repair, unpack, scan, script, upload, sort.
    Postprocess,
    /// The package's data is on its way to another folder.
    Move,
    /// A file is being moved or linked.
    Storage,
    /// An automation's actions wait, run or are tried again.
    Automation,
    /// The queue is to stop after it, and has not yet.
    StopMark,
}

impl fmt::Display for PackageHold {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotFinished => "not finished",
            Self::NotUnpacked => "not unpacked",
            Self::Files => "a file is not done",
            Self::Failed => "a file failed",
            Self::Retry => "a failed file is retried later",
            Self::Question => "a file waits for an answer",
            Self::Postprocess => "post-processing is not done",
            Self::Move => "its folder is being moved",
            Self::Storage => "a file is being moved or linked",
            Self::Automation => "an automation is not done",
            Self::StopMark => "the queue is to stop after it",
        })
    }
}

/// The finished package a removal is about.
#[derive(Clone, Copy, Debug)]
pub struct FinishedPackage {
    pub id: PackageId,
    /// When the package was completed, as the caller read it: one completed again since then is
    /// another matter, whose follow-up work the caller has not waited for.
    pub completed_at: Timestamp,
    /// Whether a package with a file that did not succeed stays.
    pub keep_failed: bool,
}

/// State, completion time, unpack result and the folder a running move comes from.
type PackageRow = (String, Option<Timestamp>, Option<String>, Option<String>);

/// The first reason to keep `package`, or `None` when nothing runs or is due for it any more.
async fn hold(
    connection: &mut SqliteConnection,
    package: &FinishedPackage,
) -> Result<Option<PackageHold>> {
    let id = package.id.to_string();
    let row: Option<PackageRow> = sqlx::query_as(
        "SELECT state, completed_at, extraction_result, previous_destination \
             FROM packages WHERE id = ?",
    )
    .bind(&id)
    .fetch_optional(&mut *connection)
    .await?;
    let Some((state, completed_at, extraction, previous_destination)) = row else {
        return Ok(Some(PackageHold::NotFinished));
    };
    if state != PackageState::Completed.to_string() || completed_at != Some(package.completed_at) {
        return Ok(Some(PackageHold::NotFinished));
    }
    if extraction == Some(rd_core::ExtractionResult::NotUnpacked.to_string()) {
        return Ok(Some(PackageHold::NotUnpacked));
    }
    if previous_destination.is_some() {
        return Ok(Some(PackageHold::Move));
    }
    let files: Vec<(String, bool, bool)> = sqlx::query_as(
        "SELECT state, next_retry_at IS NOT NULL, \
         EXISTS (SELECT 1 FROM collision_prompts WHERE download_id = downloads.id) \
         FROM downloads WHERE package_id = ?",
    )
    .bind(&id)
    .fetch_all(&mut *connection)
    .await?;
    if let Some(reason) = files
        .iter()
        .find_map(|(state, retried, asked)| file_hold(state, *retried, *asked, package.keep_failed))
    {
        return Ok(Some(reason));
    }
    let (steps, operations, runs, marked): (bool, bool, bool, bool) = sqlx::query_as(
        "SELECT \
         EXISTS (SELECT 1 FROM postprocess_steps \
                 WHERE owner_id = ?1 AND state IN ('queued', 'running')), \
         EXISTS (SELECT 1 FROM storage_operations WHERE state = 'running' AND (package_id = ?1 \
                 OR download_id IN (SELECT id FROM downloads WHERE package_id = ?1))), \
         EXISTS (SELECT 1 FROM automation_runs \
                 WHERE package_id = ?1 AND state NOT IN ('completed', 'failed')), \
         EXISTS (SELECT 1 FROM queue_stop_mark WHERE package_id = ?1 \
                 OR download_id IN (SELECT id FROM downloads WHERE package_id = ?1))",
    )
    .bind(&id)
    .fetch_one(&mut *connection)
    .await?;
    Ok(if steps {
        Some(PackageHold::Postprocess)
    } else if operations {
        Some(PackageHold::Storage)
    } else if runs {
        Some(PackageHold::Automation)
    } else if marked {
        Some(PackageHold::StopMark)
    } else {
        None
    })
}

/// Why one file keeps its package. A state nobody knows here keeps it too.
fn file_hold(state: &str, retried: bool, asked: bool, keep_failed: bool) -> Option<PackageHold> {
    let is = |wanted: DownloadState| state == wanted.to_string();
    if is(DownloadState::Completed) || is(DownloadState::Skipped) {
        None
    } else if is(DownloadState::Blocked) && asked {
        Some(PackageHold::Question)
    } else if is(DownloadState::Failed) && retried {
        Some(PackageHold::Retry)
    } else if is(DownloadState::Failed)
        || is(DownloadState::Blocked)
        || is(DownloadState::Cancelled)
    {
        keep_failed.then_some(PackageHold::Failed)
    } else {
        Some(PackageHold::Files)
    }
}

impl Database {
    /// What still keeps `package` on the list, `None` when it may go.
    ///
    /// Answered by the writer, after everything written before: the events of those writes are
    /// on the bus by the time this answers.
    pub async fn finished_package_hold(
        &self,
        package: FinishedPackage,
    ) -> Result<Option<PackageHold>> {
        self.settle_finished_package(package, false).await
    }

    /// Removes a finished package with all its rows in one transaction, unless something still
    /// runs or is due for it; answers what does. Nothing on disk is touched.
    pub async fn remove_finished_package(
        &self,
        package: FinishedPackage,
    ) -> Result<Option<PackageHold>> {
        self.settle_finished_package(package, true).await
    }

    async fn settle_finished_package(
        &self,
        package: FinishedPackage,
        remove: bool,
    ) -> Result<Option<PackageHold>> {
        writer::request(&self.writer, |reply| {
            PackagesCommand::SettleFinishedPackage {
                package,
                remove,
                reply,
            }
        })
        .await
    }

    /// Changes whenever a piece of work that keeps a finished package on the list ended.
    #[must_use]
    pub fn watch_package_work(&self) -> watch::Receiver<u64> {
        self.events.package_work().watch()
    }

    /// Says that work the store does not record ended: the pipeline let go of a package.
    pub fn package_work_ended(&self) {
        self.events.package_work().ended();
    }

    /// The files that went with [`Self::remove_finished_package`] since this was last asked, for
    /// the one reader that looks at the list now and then and may never have seen them.
    #[must_use]
    pub fn take_finished_removals(&self) -> Vec<DownloadId> {
        self.events.package_work().take_removed()
    }
}

impl Writer {
    pub(crate) async fn settle_finished_package(
        &mut self,
        package: &FinishedPackage,
        remove: bool,
    ) -> Result<Option<PackageHold>> {
        let mut transaction = self.connection.begin().await?;
        let reason = hold(&mut transaction, package).await?;
        if reason.is_some() || !remove {
            transaction.rollback().await?;
            return Ok(reason);
        }
        let id = package.id.to_string();
        let removed = sqlx::query_scalar::<_, String>(
            "DELETE FROM downloads WHERE package_id = ? RETURNING id",
        )
        .bind(&id)
        .fetch_all(&mut *transaction)
        .await?
        .iter()
        .map(|id| crate::parse_id(id))
        .collect::<Result<Vec<DownloadId>>>()?;
        remove_package_if_empty(&mut transaction, &id).await?;
        let event = rows_event(
            &removed,
            serde_json::json!({ "removed": true, "removed_package_ids": [package.id] }),
        );
        insert_event(&mut transaction, &event).await?;
        transaction.commit().await?;
        self.events.package_work().note_removed(&removed);
        let _ = self.events.send(event);
        Ok(None)
    }
}
