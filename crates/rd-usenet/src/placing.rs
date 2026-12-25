//! Moving an assembled file from staging to its place in the package folder, under the
//! collision rule (RD-1620-24).
//!
//! The rule is asked once, here: a file's name is what its articles say, so before the last
//! one there is nothing sure to ask about. The file belongs to a set whose archive and PAR2
//! names have to keep matching, which is why a file of the same set is never replaced and a
//! rule that leaves files out files them beside the existing one instead
//! ([`SchedulerHandle::place_late`]). Beside means the set as a whole, in a folder of its own,
//! which every file still on its way looks up when it is done (RD-1630-04).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rd_core::{DownloadFile, DownloadState, NzbFileStatus, NzbSegmentState};
use rd_db::Database;
use rd_files::collision_free_path;
use rd_scheduler::{FolderTurn, LateName, LatePlace, SchedulerHandle, SetFile};

use crate::{nzb_reads, runner::file_name_of};

/// The queue the file is placed for, and its row there.
pub(crate) struct Placing<'a> {
    pub queue: &'a SchedulerHandle,
    pub file: &'a DownloadFile,
}

/// Puts the assembled `part_path` into `destination`, as `name` unless the rule says
/// otherwise. `None` when the rule ended the attempt: the row says how.
///
/// Without a queue behind it (the tests of the assembly, the measurements) a taken name gets
/// a number.
pub(crate) async fn put_in_place(
    database: &Database,
    placing: Option<&Placing<'_>>,
    nzb_file: &NzbFileStatus,
    part_path: &Path,
    destination: &Path,
    name: &str,
) -> Result<Option<PathBuf>> {
    let Some(placing @ &Placing { queue, file }) = placing else {
        let path = collision_free_path(destination, name);
        commit(database, nzb_file, part_path, &path).await?;
        return Ok(Some(path));
    };
    // An answer is about the name that was asked about. A resumed file no longer knows that
    // its articles disagreed about the name, and could arrive here under another one.
    let answered = database
        .collision_prompt(file.id)
        .await?
        .filter(|prompt| prompt.decision.is_some())
        .map(|prompt| prompt.target_name);
    let name = answered.as_deref().unwrap_or(name);
    let alone = nzb_reads::is_alone(database, nzb_file.import_id).await?;
    let mut folder = queue.set_folder(file.package_id, destination).await?;
    loop {
        let turn = queue.folder_turn(&folder).await;
        // The set may have gone to a folder of its own while this waited for its turn.
        let now = queue.set_folder(file.package_id, &folder).await?;
        if now != folder {
            folder = now;
            continue;
        }
        let set = Set { alone, turn };
        match put_into(database, placing, nzb_file, part_path, &folder, name, set).await? {
            Put::Done(path) => return Ok(path),
            Put::Elsewhere(other) => folder = other,
        }
    }
}

/// What became of the file in one folder.
enum Put {
    /// It is there, or the rule ended the attempt.
    Done(Option<PathBuf>),
    /// Its set has another folder now.
    Elsewhere(PathBuf),
}

/// What [`put_into`] is asked with besides the file: whether it is its set's only one, and the
/// turn at the folder.
struct Set {
    alone: bool,
    turn: FolderTurn,
}

/// [`put_in_place`] for one folder, whose turn is held until the file is there.
async fn put_into(
    database: &Database,
    &Placing { queue, file }: &Placing<'_>,
    nzb_file: &NzbFileStatus,
    part_path: &Path,
    destination: &Path,
    name: &str,
    Set { alone, turn }: Set,
) -> Result<Put> {
    let _turn = turn;
    let path = destination.join(name);
    let mut set = SetFile::StrangersName { alone };
    if tokio::fs::try_exists(&path).await? {
        // The file may have to wait for an answer. What it is has to be on record before: the
        // verdict on the rest of the set asks whether there is recovery data.
        settle(database, file, part_path, name).await?;
        set = whose_name(database, nzb_file, file, &path, name, alone).await?;
    }
    let late = LateName {
        file,
        part_path,
        path,
        set,
    };
    match queue.place_late(late).await? {
        LatePlace::Take { path, replaces } => {
            commit(database, nzb_file, part_path, &path).await?;
            queue.placed(file, &path, replaces).await?;
            // Under the turn: a sibling may take the set elsewhere next, and this looks into the
            // file.
            settle(database, file, &path, &file_name_of(&path)?).await?;
            Ok(Put::Done(Some(path)))
        }
        LatePlace::Identical { path } => {
            // On record first, like a rename: stopped in between, the next attempt recognises
            // the file by its checksums.
            record(database, nzb_file, &path).await?;
            forget_part(database, file, part_path).await?;
            settle(database, file, &path, &file_name_of(&path)?).await?;
            Ok(Put::Done(Some(path)))
        }
        LatePlace::Elsewhere { folder } => Ok(Put::Elsewhere(folder)),
        LatePlace::Ended => Ok(Put::Done(None)),
    }
}

/// Whether the file at `path` is one of the set `nzb_file` belongs to.
async fn whose_name(
    database: &Database,
    nzb_file: &NzbFileStatus,
    file: &DownloadFile,
    path: &Path,
    name: &str,
    alone: bool,
) -> Result<SetFile> {
    let assembled_there = nzb_reads::is_another_files_output(database, nzb_file, path).await?;
    // The package may have moved since: then the rows name the files, not the output paths.
    let own = assembled_there
        || database
            .downloads_for_package(file.package_id)
            .await?
            .iter()
            .any(|other| {
                other.id != file.id
                    && other.file_name == name
                    && matches!(
                        other.state,
                        DownloadState::Completed | DownloadState::Verifying
                    )
            });
    Ok(if own {
        SetFile::OwnName
    } else {
        SetFile::StrangersName { alone }
    })
}

/// Persists the intended path, then renames: after a crash the worker can either resume the
/// still-present `.part` file or recognise the already renamed final file.
async fn commit(
    database: &Database,
    nzb_file: &NzbFileStatus,
    part_path: &Path,
    path: &Path,
) -> Result<()> {
    record(database, nzb_file, path).await?;
    tokio::fs::rename(part_path, path)
        .await
        .with_context(|| format!("commit decoded file {}", path.display()))
}

async fn record(database: &Database, nzb_file: &NzbFileStatus, path: &Path) -> Result<()> {
    let stored = path.to_str().context("NZB output path is not UTF-8")?;
    database
        .checkpoint_nzb_file_output(nzb_file.id, stored.to_owned())
        .await?;
    Ok(())
}

/// Ends a question whose file is in place: the part file, if one is left, is a second copy.
pub(crate) async fn forget_part(
    database: &Database,
    file: &DownloadFile,
    part_path: &Path,
) -> Result<()> {
    if let Err(error) = tokio::fs::remove_file(part_path).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(download_id = %file.id, %error, "the part file was not removed");
    }
    database.clear_collision_prompt(file.id).await
}

/// Takes a file with holes back into staging when a stop came between its rename and its
/// record. It is this download's own: assembled again from nothing, it would meet itself under
/// its name and the rule would treat it as somebody else's.
///
/// Its checksums are the proof, one per article it has. A file without holes is adopted before
/// this is asked (`worker::recovered_file_path`).
pub(crate) async fn take_back(
    nzb_file: &NzbFileStatus,
    destination: &Path,
    part_path: &Path,
) -> Result<()> {
    let confirmed = nzb_file
        .segments
        .iter()
        .filter(|segment| segment.state == NzbSegmentState::Completed)
        .count();
    if confirmed == 0
        || confirmed == nzb_file.segments.len()
        || tokio::fs::try_exists(part_path).await?
    {
        return Ok(());
    }
    let Some(path) = crate::worker::stored_output(nzb_file, destination)? else {
        return Ok(());
    };
    if crate::assembly_resume::holds_confirmed_articles(nzb_file, &path).await? {
        let (from, to) = (path.clone(), part_path.to_path_buf());
        tokio::task::spawn_blocking(move || {
            rd_files::open_in_staging(&to, || std::fs::rename(&from, &to))
        })
        .await?
        .with_context(|| format!("take {} back into staging", path.display()))?;
        tracing::info!(nzb_file_id = %nzb_file.id, "a stop left the file without its record; it is taken up again");
    }
    Ok(())
}

/// The name is known now, so the PAR2 question is asked again (RD-108-23).
///
/// Every decision taken at enqueue time rested on the subject line; an obfuscated post leaves
/// that useless. The file on disk settles it: its name, and its header - SABnzbd's
/// `handle_par2` recognises the file by content, and so does this.
pub(crate) async fn settle(
    database: &Database,
    file: &DownloadFile,
    path: &Path,
    final_name: &str,
) -> Result<()> {
    let on_disk = path.to_path_buf();
    let content_is_par2 =
        tokio::task::spawn_blocking(move || rd_files::has_par2_magic(&on_disk)).await?;
    let postponed = database
        .settle_nzb_recovery(file.id, final_name.to_owned(), content_is_par2)
        .await?;
    if postponed > 0 {
        tracing::info!(
            download_id = %file.id,
            index = final_name,
            postponed,
            "main PAR2 index assembled; the set's waiting volumes are postponed"
        );
    }
    Ok(())
}
