//! The recorded progress of a transfer and its partial file, kept in step (RD-1620-07).
//!
//! The chunk rows say up to where each part of the file is on the disk, and a resume continues
//! there. That is only true while the `.part` they describe is there: opening a missing one
//! creates it at its full length, all zeros, and only what the rows call missing is fetched.
//! The file then has the right length and nothing without a checksum notices.
//!
//! Two rules keep them in step. Whoever deletes the `.part` resets the rows **first**
//! ([`forget_progress`]): a stop in between leaves a file no row counts on, which the next
//! attempt discards; the other order leaves rows that count on a file that is gone. And an
//! attempt looks before it continues ([`settle_part`]), for every way a file can go without the
//! service: deleted by hand, a folder cleaned up, a move that could not carry it over.
//!
//! A `.part` that is there can still be the wrong one (RD-1630-04): the drive was gone, the
//! download started over on the disk below its mount point, and the drive came back with the
//! first attempt's file, as long as the new one. So a note beside the `.part` names the plan it
//! is written by, the id of the plan's first chunk, which every new plan has a new one of
//! ([`note_plan`]). A `.part` whose note names another plan does not count.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rd_core::{DownloadFile, Failure, FailureKind};
use rd_db::PersistedChunk;

use crate::SchedulerHandle;

/// The note of the plan `part_path` is written by.
pub(crate) fn note_of(part_path: &Path) -> PathBuf {
    part_path.with_extension("plan")
}

/// What the note of a file written by `chunks` says; `None` for one without chunks, whose
/// runner resumes by the length of the file.
fn plan_name(chunks: &[PersistedChunk]) -> Option<String> {
    chunks
        .iter()
        .min_by_key(|chunk| chunk.start)
        .map(|chunk| chunk.id.to_string())
}

/// The plan noted beside `part_path`. An empty note is what a stop while it was written left,
/// and says nothing.
async fn noted(part_path: &Path) -> Option<String> {
    let note = tokio::fs::read_to_string(note_of(part_path)).await.ok()?;
    let note = note.trim();
    (!note.is_empty()).then(|| note.to_owned())
}

/// Notes the plan `file` is about to be written by, before its `.part` is opened. An error is
/// one of this machine.
pub(crate) async fn note_plan(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    part_path: &Path,
) -> Result<()> {
    let transfer = scheduler.database.load_transfer(file.id).await?;
    let Some(plan) = plan_name(&transfer.chunks) else {
        return Ok(());
    };
    if noted(part_path).await.as_ref() == Some(&plan) {
        return Ok(());
    }
    let note = note_of(part_path);
    tokio::task::spawn_blocking(move || {
        use std::io::Write as _;
        let mut file = std::fs::File::create(&note)?;
        file.write_all(plan.as_bytes())?;
        // Before any progress that counts on it is recorded.
        file.sync_all()
    })
    .await?
    .context("note the partial file's plan")
}

/// Fails unless the finished `.part` is the one this download's recorded plan was written into,
/// and while the drive it goes to is missing.
pub(crate) async fn ensure_own_part(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    part_path: &Path,
) -> Result<()> {
    if let Some(failure) = scheduler.waits_for_drive(file).await? {
        return Err(anyhow::Error::new(failure));
    }
    let transfer = scheduler.database.load_transfer(file.id).await?;
    let plan = plan_name(&transfer.chunks);
    if plan.is_none() || noted(part_path).await == plan {
        return Ok(());
    }
    Err(anyhow::Error::new(Failure::coded(
        FailureKind::Transient {
            retry_after_seconds: None,
        },
        rd_http::LOCAL_IO_CODE,
        "the partial file is not the one that was written; was the drive it is on changed?"
            .to_owned(),
    )))
}

/// Resets the recorded progress of `file`, ahead of its `.part` being deleted. A row without
/// progress keeps what it has: its announced size is still good for the next attempt.
pub(crate) async fn forget_progress(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
) -> Result<()> {
    // Read again: `file` is the row as the attempt started, before it loaded anything.
    let recorded = scheduler
        .database
        .get_download(file.id)
        .await?
        .is_some_and(|row| row.committed_bytes.get() > 0);
    if recorded {
        scheduler.database.reset_transfer(file.id).await?;
    }
    Ok(())
}

/// Brings the recorded chunks and the `.part` together before a transfer opens it. `true` when
/// the file starts from zero although progress was recorded, so its chunks have to be planned
/// again.
///
/// Asked only after [`crate::finish::adopt_existing_final`]: "progress recorded and no `.part`"
/// is also what a stop right after the promoting rename leaves, and that file is finished.
pub(crate) async fn settle_part(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    part_path: &Path,
) -> Result<bool> {
    let chunks = scheduler.database.load_transfer(file.id).await?.chunks;
    let needed = chunks
        .iter()
        .filter(|chunk| chunk.committed > chunk.start)
        .map(|chunk| chunk.committed)
        .max();
    let Some(needed) = needed else {
        // Nothing of it counts, and with no size announced nothing would cut its tail off.
        discard_part(part_path).await;
        return Ok(false);
    };
    // A file without a note is taken as it is: it was begun before there were notes.
    let another = noted(part_path)
        .await
        .is_some_and(|noted| plan_name(&chunks).is_some_and(|plan| plan != noted));
    if !another && rd_files::part_holds(part_path, needed).await? {
        return Ok(false);
    }
    tracing::warn!(
        download_id = %file.id,
        needed,
        another,
        "the partial file is missing, shorter than its recorded progress or of another attempt; \
         the download starts over"
    );
    scheduler.database.reset_transfer(file.id).await?;
    discard_part(part_path).await;
    Ok(true)
}

/// Deletes a `.part` that is no longer wanted, and its note; one that stays is only logged.
pub(crate) async fn discard_part(part_path: &Path) {
    discard(part_path).await;
    discard_note(part_path).await;
}

/// Deletes the note of a `.part` that is gone or has become the finished file.
pub(crate) async fn discard_note(part_path: &Path) {
    discard(&note_of(part_path)).await;
}

async fn discard(path: &Path) {
    if let Err(error) = tokio::fs::remove_file(path).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(path = %path.display(), %error, "the part file was not discarded");
    }
}
