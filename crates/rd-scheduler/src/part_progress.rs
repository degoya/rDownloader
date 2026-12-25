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
//!
//! A second note says which progress only a broken connection left (`rd_files::note_kept`,
//! RD-1650-18). It is continued only where something proves that the source still has the same
//! file ([`continuation_proven`]); otherwise, and where it cannot be continued, the download starts
//! over ([`start_over_kept`], [`give_up_kept`]). Progress of an ordinary checkpoint waits for the
//! person.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rd_core::{DownloadFile, Failure, FailureKind};
use rd_db::PersistedChunk;

use crate::SchedulerHandle;

/// The notes beside `part_path`, whichever of them are there.
pub(crate) fn notes_of(part_path: &Path) -> [PathBuf; 3] {
    let [kept, half_written] = rd_files::kept_notes(part_path);
    [note_of(part_path), kept, half_written]
}

/// The note of the plan `part_path` is written by.
fn note_of(part_path: &Path) -> PathBuf {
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
        let mut file = rd_files::open_in_staging(&note, || std::fs::File::create(&note))?;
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

/// Deletes the notes of a `.part` that is gone or has become the finished file.
pub(crate) async fn discard_note(part_path: &Path) {
    for note in notes_of(part_path) {
        discard(&note).await;
    }
}

/// The chunks with progress on record, split into those a broken connection alone brought that
/// far and the others, and the `.part` they are about.
struct Recorded {
    part: PathBuf,
    kept: Vec<PersistedChunk>,
    checked: usize,
}

async fn recorded(scheduler: &SchedulerHandle, file: &DownloadFile) -> Result<Option<Recorded>> {
    let transfer = scheduler.database.load_transfer(file.id).await?;
    let Some(package) = scheduler.database.get_package(file.package_id).await? else {
        return Ok(None);
    };
    let part = Path::new(&package.destination)
        .join(".rdownloader")
        .join(format!("{}.part", file.id));
    let (mut kept, mut checked) = (Vec::new(), 0);
    for chunk in transfer.chunks {
        if chunk.committed <= chunk.start {
            continue;
        }
        if rd_files::kept_up_to(&part, &chunk.id.to_string()).await >= chunk.committed {
            kept.push(chunk);
        } else {
            checked += 1;
        }
    }
    Ok(Some(Recorded {
        part,
        kept,
        checked,
    }))
}

/// Whether there is progress on record and all of it is only what a broken connection left.
pub(crate) async fn only_kept(scheduler: &SchedulerHandle, file: &DownloadFile) -> Result<bool> {
    Ok(recorded(scheduler, file)
        .await?
        .is_some_and(|recorded| recorded.checked == 0 && !recorded.kept.is_empty()))
}

/// Whether something proves that a continuation joins two parts of the same file: a validator the
/// server gave then and gives now, or a checksum of the whole file (`checksum`), which is checked
/// before the file is put in its place. The length alone does not.
pub(crate) fn continuation_proven(
    checksum: bool,
    transfer: &rd_db::TransferMetadata,
    etag: Option<&str>,
    last_modified: Option<&str>,
) -> bool {
    // A weak `ETag` stands for equivalent content, not for the same bytes.
    let same_etag =
        etag.is_some_and(|etag| !etag.starts_with("W/")) && transfer.etag.as_deref() == etag;
    let same_date = last_modified.is_some() && transfer.last_modified.as_deref() == last_modified;
    checksum || same_etag || same_date
}

/// Gives up what only a broken connection left where nothing proves its continuation: the whole
/// progress when there is no other ([`start_over_kept`]), else the chunks concerned. `false` when
/// there was none.
pub(crate) async fn give_up_kept(scheduler: &SchedulerHandle, file: &DownloadFile) -> Result<bool> {
    if start_over_kept(scheduler, file).await? {
        return Ok(true);
    }
    let Some(recorded) = recorded(scheduler, file).await? else {
        return Ok(false);
    };
    for chunk in &recorded.kept {
        scheduler
            .database
            .rewind_chunk(chunk.id, chunk.start)
            .await?;
        take_back(&recorded.part, chunk.id, 0).await;
    }
    Ok(!recorded.kept.is_empty())
}

/// Lowers what the note says about `chunk_id`, after the row. One that stays too high only gives up
/// more than it had to, so it is logged.
async fn take_back(part_path: &Path, chunk_id: rd_core::ChunkId, up_to: u64) {
    if let Err(error) = rd_files::note_kept(part_path, &chunk_id.to_string(), up_to).await {
        tracing::warn!(path = %part_path.display(), %error, "a partial file's note was not updated");
    }
}

/// After a checksum that failed: a file put together behind what a broken connection left is
/// given up whole, so that the next attempt does not go on from the same bytes. Any other stays.
pub(crate) async fn give_up_continued(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    part_path: &Path,
) -> Result<()> {
    if rd_files::any_kept(part_path).await {
        forget_progress(scheduler, file).await?;
        discard_part(part_path).await;
    }
    Ok(())
}

/// Resets the progress of `file` when it is [`only_kept`]. The `.part` goes with the next
/// [`settle_part`], as one no row counts on.
pub(crate) async fn start_over_kept(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
) -> Result<bool> {
    if !only_kept(scheduler, file).await? {
        return Ok(false);
    }
    tracing::info!(
        download_id = %file.id,
        "what a broken connection left cannot be continued; the download starts over"
    );
    scheduler.database.reset_transfer(file.id).await?;
    Ok(true)
}

/// Records what broken connections left of one download.
pub(crate) struct Keeper {
    database: rd_db::Database,
    id: rd_core::DownloadId,
    part_path: PathBuf,
    /// Two chunks that break at the same time write the same note.
    turn: tokio::sync::Mutex<()>,
}

impl Keeper {
    pub(crate) fn new(scheduler: &SchedulerHandle, file: &DownloadFile, part_path: &Path) -> Self {
        Self {
            database: scheduler.database.clone(),
            id: file.id,
            part_path: part_path.to_path_buf(),
            turn: tokio::sync::Mutex::default(),
        }
    }

    /// Records `committed_offset` for the chunk. While nothing but such bytes is on record for
    /// it, the note says so first; without the note they are not recorded.
    pub(crate) async fn keep(
        &self,
        chunk_id: rd_core::ChunkId,
        committed_offset: u64,
    ) -> Result<()> {
        let _turn = self.turn.lock().await;
        let transfer = self.database.load_transfer(self.id).await?;
        if let Some(chunk) = transfer.chunks.iter().find(|chunk| chunk.id == chunk_id) {
            if committed_offset <= chunk.committed {
                return Ok(());
            }
            if (chunk.committed <= chunk.start || self.is_kept(chunk_id, chunk.committed).await)
                && let Err(error) =
                    rd_files::note_kept(&self.part_path, &chunk_id.to_string(), committed_offset)
                        .await
            {
                tracing::warn!(download_id = %self.id, %error, "what arrived is not recorded");
                return Ok(());
            }
        }
        // The note says how far, the row does not count it yet: the next attempt starts where the
        // row says, and the note is about nothing.
        rd_core::failpoint!("scheduler.after_kept_note", || anyhow::anyhow!(
            "crash point: scheduler.after_kept_note"
        ));
        self.database
            .checkpoint_chunk(chunk_id, committed_offset)
            .await
    }

    /// Takes back what the note says past `committed`, after the chunk was put back to there.
    pub(crate) async fn put_back(&self, chunk_id: rd_core::ChunkId, committed: u64) {
        let _turn = self.turn.lock().await;
        let key = chunk_id.to_string();
        if rd_files::kept_up_to(&self.part_path, &key).await > committed {
            take_back(&self.part_path, chunk_id, committed).await;
        }
    }

    /// Whether the chunk's progress up to `committed` is only what a broken connection left.
    pub(crate) async fn is_kept(&self, chunk_id: rd_core::ChunkId, committed: u64) -> bool {
        rd_files::kept_up_to(&self.part_path, &chunk_id.to_string()).await >= committed
    }
}

pub(crate) async fn discard(path: &Path) {
    if let Err(error) = tokio::fs::remove_file(path).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(path = %path.display(), %error, "the part file was not discarded");
    }
}
