//! Archive extraction into the package folder, or a folder per archive, plus optional deletion
//! of the volumes (`unpack_volumes.rs`).

use std::path::{Path, PathBuf};

use anyhow::Result;
use rd_core::{DownloadFile, DownloadState, PostprocessKind, PostprocessState, PostprocessStep};
use rd_postprocess::{
    ArchiveLimits, ArchiveSet, ExternalRarTool, ExtractRequest, extract_with_passwords,
};

use crate::{
    ExtractionTrigger, Inner,
    pipeline::archive_kind,
    steps::{
        Outcome, checkpoint, checkpoint_coded, codes, drain_progress, extraction_outcome,
        find_step, path_string,
    },
    sync_job::{self, Secured, Unsynced},
};

#[path = "unpack_place.rs"]
mod place;
#[path = "unpack_record.rs"]
mod record;
#[path = "unpack_target.rs"]
mod target;
#[path = "unpack_volumes.rs"]
mod volumes;

pub(crate) use target::UnpackTarget;
use volumes::Leaving;
pub(crate) use volumes::finish_deletions;

/// The tool that was found is older than its security floor (security review 2026-09-28,
/// finding 5), with `{tool}`, `{found}` and `{minimum}`.
pub(crate) const TOOL_OUTDATED: &str = "extract.tool_outdated";

/// The tool's version could not be read, and `refuse_unknown_archive_tool_version` refuses such
/// a tool (RD-1420-03), with `{tool}` and `{minimum}`, the floor that could not be checked.
pub(crate) const TOOL_VERSION_UNKNOWN: &str = "extract.tool_version_unknown";

pub(crate) struct UnpackContext<'a> {
    pub owner: &'a str,
    pub directory: &'a Path,
    pub downloads: &'a [DownloadFile],
    pub candidates: &'a [Option<String>],
    pub limits: ArchiveLimits,
    pub rar_tool: Option<ExternalRarTool>,
    /// Why there is no tool, when the two RAR settings contradict each other (RD-107-11).
    pub rar_conflict: Option<String>,
    /// Why there is no tool, when the one found is below its security floor.
    pub rar_outdated: Option<crate::settings::OutdatedTool>,
    pub delete_volumes: bool,
    /// The sets came out of the package's archives.
    pub nested: bool,
    /// The files content must not replace: the volumes of every set of the package, unpacked
    /// already or not, its PAR2 files, and what other packages have in the folder.
    pub needed: Vec<PathBuf>,
    pub trigger: ExtractionTrigger,
    pub target: UnpackTarget,
    /// Sets unpacked while the package downloaded, to be moved into place rather than unpacked
    /// again; empty when they are not to be used (RD-1100-07).
    pub direct: &'a [crate::direct_unpack::Staged],
    /// Where a sync that failed is noted (RD-1650-25).
    pub unsynced: &'a Unsynced,
}

/// Whether an earlier run unpacked archives of the package and left records to go on from; the
/// archives can be gone since (RD-1650-31).
pub(crate) fn unpacked_before(steps: &[PostprocessStep]) -> bool {
    steps.iter().any(place::goes_on)
}

/// How the unpack of a package's sets ended, from the best to the worst: of several, the largest is
/// the package's.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum UnpackEnd {
    Done,
    /// No program is there for a set; its archives stay for a later run (RD-1650-25).
    NotUnpacked,
    Failed,
    /// As [`crate::steps::StepEnd::Stopped`].
    Stopped,
}

/// Whether `set` is unpacked by an external program.
pub(crate) fn needs_tool(set: &ArchiveSet) -> bool {
    set.kind == rd_files::ArchiveKind::Rar
        || (set.kind == rd_files::ArchiveKind::Zip && set.is_multipart())
}

/// Extracts every set; `Stopped` as soon as a stop kept one from being finished.
pub(crate) async fn run(
    inner: &Inner,
    context: &UnpackContext<'_>,
    steps: &[PostprocessStep],
    sets: &[ArchiveSet],
) -> Result<UnpackEnd> {
    let mut end = UnpackEnd::Done;
    let destinations = context.target.destinations(context.directory, sets);
    for (set, destination) in sets.iter().zip(destinations) {
        end = end.max(unpack_set(inner, context, steps, set, destination).await?);
        if end == UnpackEnd::Stopped {
            break;
        }
    }
    Ok(end)
}

/// One set: skipped when done, refused without a tool, otherwise unpacked (or adopted) into
/// `destination`, and its volumes deleted where they are to go.
async fn unpack_set(
    inner: &Inner,
    context: &UnpackContext<'_>,
    steps: &[PostprocessStep],
    set: &ArchiveSet,
    destination: PathBuf,
) -> Result<UnpackEnd> {
    let source = path_string(set.first())?;
    let kind = archive_kind(set);
    let existing = find_step(steps, kind, &source);
    // Archives are unpacked into an existing folder (merged, replacing same-named
    // entries); a manual run therefore always re-extracts.
    if existing.is_some_and(|step| step.state == PostprocessState::Completed)
        && context.trigger == ExtractionTrigger::Auto
    {
        return Ok(UnpackEnd::Done);
    }
    if needs_tool(set) && context.rar_tool.is_none() {
        return refuse_without_tool(inner, context, kind, &source).await;
    }
    // A folder of its own has to exist before the merge can move anything into it. An
    // existing one is kept: a rerun after a crash finishes what the first run began.
    if context.target.makes_folders()
        && let Err(error) = tokio::fs::create_dir_all(rd_files::long_path(&destination)).await
    {
        folder_failed(inner, context, kind, &source, &destination, error).await?;
        return Ok(UnpackEnd::Failed);
    }
    remove_stale_staging(inner, context, &destination).await?;
    crate::steps::stage(
        inner,
        context.owner,
        rd_core::PostprocessStage::Extracting,
        set.first()
            .file_name()
            .map(|n| n.to_string_lossy().into_owned()),
    )
    .await?;
    let destination_text = path_string(&destination)?;
    let volume_ids = volumes_of(context, set);
    transition_volumes(inner, &volume_ids, DownloadState::Extracting).await;
    checkpoint(
        inner,
        context.owner,
        kind,
        &source,
        PostprocessState::Running,
        Some(destination_text.clone()),
        None,
    )
    .await?;
    let target = destination.clone();
    // Looked at before anything is unpacked: only these files are deleted afterwards, whatever
    // has their names by then (RD-1650-06).
    let seen = if context.delete_volumes {
        Some(volumes::seen(set).await)
    } else {
        None
    };
    let extracted = extract_or_adopt(inner, context, set, destination, kind, &source).await?;
    if let Ok(unpacked) = &extracted.1 {
        record::store(
            inner,
            context.owner,
            context.directory,
            &target,
            context.target.makes_folders(),
            &unpacked.placed,
        )
        .await;
    }
    transition_volumes(inner, &volume_ids, DownloadState::Completed).await;
    // Before the set is recorded as unpacked: a stop in here leaves its step running and the
    // volumes in place, and the next start unpacks it again. What is to become of the volumes is
    // recorded before that as well, because no start looks at the set after it (RD-1650-31).
    let mut leaving = None;
    if let (Ok(unpacked), Some(seen)) = (&extracted.1, seen) {
        let (files, folders) = unpacked.content(&target);
        match sync_job::secure(inner, context.unsynced, context.directory, files, folders).await? {
            Secured::Stopped => return Ok(UnpackEnd::Stopped),
            Secured::Failed(detail) => {
                volumes::keep(inner, context.owner, &source, detail).await?;
            }
            Secured::Done => leaving = Leaving::record(inner, context, set, seen).await?,
        }
    }
    if !record_result(inner, context, kind, &source, destination_text, extracted).await? {
        return Ok(UnpackEnd::Failed);
    }
    if let Some(leaving) = leaving {
        // A stop here leaves the archives of a set that is recorded as unpacked; the next start
        // deletes them (recovery matrix).
        rd_core::failpoint!("postprocess.before_archives_deleted", || anyhow::anyhow!(
            "crash point"
        ));
        leaving
            .delete(inner, context.owner, context.directory)
            .await?;
    }
    Ok(UnpackEnd::Done)
}

/// Records a set that needs an external tool when there is none: not unpacked when none was found,
/// failed when the one found is refused.
async fn refuse_without_tool(
    inner: &Inner,
    context: &UnpackContext<'_>,
    kind: PostprocessKind,
    source: &str,
) -> Result<UnpackEnd> {
    // A missing tool is a question that could not be asked; a contradiction between
    // `rar_tool` and `rar_executable` is a misconfiguration, and saying so is the whole
    // point of detecting it (RD-107-11). An outdated tool is refused, not missing.
    let (state, outcome) = match (&context.rar_conflict, &context.rar_outdated) {
        (Some(conflict), _) => (
            PostprocessState::Failed,
            extraction_outcome(&rd_postprocess::ExtractionError::ToolMismatch(
                conflict.clone(),
            )),
        ),
        (None, Some(outdated)) => (PostprocessState::Failed, outdated_outcome(outdated)),
        (None, None) => (
            PostprocessState::Skipped,
            Outcome {
                code: rd_core::NOT_UNPACKED_CODE,
                params: rd_core::MessageParams::new(),
                message: Some("no unpack program (unrar or 7-Zip) was found".to_owned()),
            },
        ),
    };
    let end = if state == PostprocessState::Failed {
        UnpackEnd::Failed
    } else {
        UnpackEnd::NotUnpacked
    };
    checkpoint_coded(inner, context.owner, kind, source, state, None, outcome).await?;
    Ok(end)
}

/// Records a set whose own folder could not be created.
async fn folder_failed(
    inner: &Inner,
    context: &UnpackContext<'_>,
    kind: PostprocessKind,
    source: &str,
    destination: &Path,
    error: std::io::Error,
) -> Result<()> {
    let error = rd_postprocess::ExtractionError::Other(anyhow::Error::new(error).context(format!(
        "create extraction folder {}",
        destination.display()
    )));
    checkpoint_coded(
        inner,
        context.owner,
        kind,
        source,
        PostprocessState::Failed,
        Some(path_string(destination)?),
        extraction_outcome(&error),
    )
    .await
}

/// The downloads that are volumes of `set`.
fn volumes_of(context: &UnpackContext<'_>, set: &ArchiveSet) -> Vec<rd_core::DownloadId> {
    context
        .downloads
        .iter()
        .filter(|file| {
            set.volumes
                .iter()
                .any(|volume| *volume == context.directory.join(&file.file_name))
        })
        .map(|file| file.id)
        .collect()
}

/// Moves every one of `ids` to `state`, one after the other. A refused or failed transition
/// does not stop the rest; it is logged with the volume's id, since it leaves that volume in
/// a state the unpack did not mean for it (TR-09).
async fn transition_volumes(inner: &Inner, ids: &[rd_core::DownloadId], state: DownloadState) {
    for id in ids {
        if let Err(error) = inner.database.transition_download(*id, state).await {
            tracing::warn!(download_id = %id, %state, error = %format!("{error:#}"), "an archive volume did not move to its unpack state");
        }
    }
}

/// What extracting `set` came to: the code a success is recorded with, and the result.
type Extracted = (
    &'static str,
    std::result::Result<place::Unpacked, rd_postprocess::ExtractionError>,
);

/// Moves the set's direct unpack into place, or extracts it when there is none (or its move
/// failed), with the progress drained into the step until the extraction ends.
async fn extract_or_adopt(
    inner: &Inner,
    context: &UnpackContext<'_>,
    set: &ArchiveSet,
    destination: PathBuf,
    kind: PostprocessKind,
    source: &str,
) -> Result<Extracted> {
    let (progress_tx, progress_rx) = tokio::sync::mpsc::unbounded_channel();
    let drain = tokio::spawn(drain_progress(
        inner.database.clone(),
        context.owner.to_owned(),
        kind,
        source.to_owned(),
        rd_core::PostprocessStage::Extracting,
        progress_rx,
    ));
    let target = place::Target {
        set,
        destination: &destination,
        kind,
        source,
    };
    let adopted = match context.direct.iter().find(|staged| staged.is_for(set)) {
        Some(staged) => place::adopt(inner, context, &target, staged).await?,
        None => None,
    };
    let completed_code = if adopted.is_some() {
        codes::UNPACK_COMPLETED_DIRECT
    } else {
        codes::UNPACK_COMPLETED
    };
    let result = match adopted {
        Some(unpacked) => {
            // Nothing to report progress on; the drain ends with its last sender.
            drop(progress_tx);
            Ok(unpacked)
        }
        None => {
            let extracted = extract_with_passwords(
                ExtractRequest {
                    set,
                    destination: destination.clone(),
                    limits: context.limits,
                    rar_tool: context.rar_tool.clone(),
                    merge: true,
                    progress: Some(progress_tx),
                },
                context.candidates,
            )
            .await;
            match extracted {
                Ok(extraction) => place::move_in(
                    inner,
                    context,
                    &target,
                    extraction.staging.as_deref(),
                    extraction.report,
                )
                .await?
                .map_err(rd_postprocess::ExtractionError::Other),
                Err(error) => Err(error),
            }
        }
    };
    let _ = drain.await;
    Ok((completed_code, result))
}

/// Records how the set's extraction ended; `false` when it failed.
async fn record_result(
    inner: &Inner,
    context: &UnpackContext<'_>,
    kind: PostprocessKind,
    source: &str,
    destination_text: String,
    (completed_code, result): Extracted,
) -> Result<bool> {
    match result {
        Ok(unpacked) => {
            // A stop here leaves the set unpacked and its step `Running`: the next start
            // unpacks it again into the same place (RD-180-12, recovery matrix).
            rd_core::failpoint!("postprocess.before_unpack_recorded", || anyhow::anyhow!(
                "crash point"
            ));
            checkpoint_coded(
                inner,
                context.owner,
                kind,
                source,
                PostprocessState::Completed,
                Some(destination_text),
                place::completed_outcome(completed_code, &unpacked),
            )
            .await?;
            Ok(true)
        }
        Err(error) => {
            checkpoint_coded(
                inner,
                context.owner,
                kind,
                source,
                PostprocessState::Failed,
                Some(destination_text),
                extraction_outcome(&error),
            )
            .await?;
            Ok(false)
        }
    }
}

/// Removes the staging directories a killed extraction left in `destination` (RD-180-12).
///
/// A job unpacks one set at a time and removes its own staging directory once the merge is done,
/// so a `.rd-x` directory that is there before an extraction starts belongs to a run that was
/// killed half way. Its partial output is not package content, and left alone it would stay in
/// the folder for good. The one exception is a set unpacked while the package downloaded and not
/// adopted yet (`direct`, RD-1100-07): its staging directory is the finished set. Another package
/// that has the folder and unpacks while it downloads keeps its own as well (RD-1650-04).
async fn remove_stale_staging(
    inner: &Inner,
    context: &UnpackContext<'_>,
    destination: &Path,
) -> Result<()> {
    let package = crate::shared_folder::package_id(context.owner)?;
    let prefix = rd_postprocess::STAGING_PREFIX;
    crate::direct_unpack::remove_stale(inner, package, destination, prefix, context.direct).await;
    Ok(())
}

/// The step outcome for a tool refused for its version: the code with the tool, the version it
/// reported and the floor, so the interface can say which update is missing. A version that
/// could not be read has a code of its own, without `{found}`.
fn outdated_outcome(outdated: &crate::settings::OutdatedTool) -> Outcome<'static> {
    if outdated.unknown {
        return Outcome {
            code: TOOL_VERSION_UNKNOWN,
            params: [
                ("tool".to_owned(), outdated.tool.to_owned()),
                ("minimum".to_owned(), outdated.minimum.clone()),
            ]
            .into_iter()
            .collect(),
            message: Some(format!(
                "the version of {} could not be read, and extraction is set to refuse such a tool",
                outdated.tool
            )),
        };
    }
    Outcome {
        code: TOOL_OUTDATED,
        params: [
            ("tool", outdated.tool.to_owned()),
            ("found", outdated.found.clone()),
            ("minimum", outdated.minimum.clone()),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect(),
        message: Some(format!(
            "{} {} is below the version extraction needs ({} or newer)",
            outdated.tool, outdated.found, outdated.minimum
        )),
    }
}
