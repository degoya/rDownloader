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

use std::path::Path;

use anyhow::Result;
use rd_core::DownloadFile;

use crate::SchedulerHandle;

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
    let needed = scheduler
        .database
        .load_transfer(file.id)
        .await?
        .chunks
        .iter()
        .filter(|chunk| chunk.committed > chunk.start)
        .map(|chunk| chunk.committed)
        .max();
    let Some(needed) = needed else {
        // Nothing of it counts, and with no size announced nothing would cut its tail off.
        discard_part(part_path).await;
        return Ok(false);
    };
    if rd_files::part_holds(part_path, needed).await? {
        return Ok(false);
    }
    tracing::warn!(
        download_id = %file.id,
        needed,
        "the partial file is missing or shorter than its recorded progress; the download starts over"
    );
    scheduler.database.reset_transfer(file.id).await?;
    discard_part(part_path).await;
    Ok(true)
}

/// Deletes a `.part` that is no longer wanted; one that stays is only logged.
pub(crate) async fn discard_part(part_path: &Path) {
    if let Err(error) = tokio::fs::remove_file(part_path).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(path = %part_path.display(), %error, "the part file was not discarded");
    }
}
