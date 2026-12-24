//! PAR2 verification/repair for every main index of a Usenet package.

use std::path::{Path, PathBuf};

use anyhow::Result;
use rd_core::{PostprocessKind, PostprocessState, PostprocessStep};
use rd_postprocess::{Par2Error, is_main_par2, par2_set, verify_set};

use crate::{
    Inner,
    package_job::Run,
    steps::{
        Outcome, StepEnd, checkpoint, checkpoint_coded, codes, find_step, path_string, truncate,
    },
    sync_job::{self, Secured},
};

/// Stable code for a set whose figures are outside what is read at all (RD-1620-06), with the
/// limit it does not keep as `detail`.
pub(crate) const LIMITS_EXCEEDED: &str = "postprocess.par2_limits";

/// Stable code for a recovery set that cannot close the gap it measured.
pub(crate) const NOT_ENOUGH_BLOCKS: &str = "postprocess.par2_not_enough_blocks";

/// One index that measured a gap it cannot close from what is on disk.
///
/// Carried out of the stage rather than acted on inside it: whether the gap is fatal depends
/// on recovery volumes that were never downloaded, and those are a queue matter, not a PAR2
/// one (RD-107-04).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct BlockShortfall {
    /// The main index that reported the gap.
    pub index: PathBuf,
    /// Recovery blocks the repair is missing.
    pub needed: u32,
    /// Recovery blocks the set already offers on disk.
    pub available: u32,
}

/// What the PAR2 stage found out.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Par2Outcome {
    /// Every index verified or repaired successfully.
    pub ok: bool,
    /// At least one index produced a verdict about the payload.
    ///
    /// A package with no index at all, or one whose every index turned out to be unreadable,
    /// has *not* been told anything about its files — that is what sends the substitute
    /// checks (SFV, RAR test) in, instead of treating silence as an answer (RD-104-04).
    pub answered: bool,
    /// The indexes that are short of recovery blocks, with how short they are.
    pub shortfalls: Vec<BlockShortfall>,
    /// An index found damaged or missing files, repaired or not: what a tool read of those
    /// files before the repair is not to be trusted (RD-1100-07, direct unpack).
    pub repaired: bool,
}

/// Verifies and repairs every main index of a package.
pub(crate) async fn run(
    inner: &Inner,
    owner: &str,
    steps: &[PostprocessStep],
    files: &[PathBuf],
    directory: &Path,
) -> Result<Par2Outcome> {
    let mut ok = true;
    let mut answered = false;
    let mut shortfalls = Vec::new();
    let mut repaired = false;
    for index in files.iter().filter(|path| is_main_par2(path)) {
        let source = path_string(index)?;
        if let Some(step) = find_step(steps, PostprocessKind::Par2, &source)
            .filter(|step| step.state == PostprocessState::Completed)
        {
            // A previous run already verified this index; that verdict still stands, and so
            // does what it had to repair.
            answered = true;
            repaired = repaired || step_repaired(step);
            continue;
        }
        crate::steps::stage(
            inner,
            owner,
            rd_core::PostprocessStage::Repairing,
            index.file_name().map(|n| n.to_string_lossy().into_owned()),
        )
        .await?;
        checkpoint(
            inner,
            owner,
            PostprocessKind::Par2,
            &source,
            PostprocessState::Running,
            None,
            None,
        )
        .await?;
        // Every volume of a set describes the same files, so a corrupt main index is a
        // reason to ask a sibling rather than to give up on the package (RD-104-04).
        let candidates = par2_set(index, files);
        match verify_set(&candidates, directory).await {
            Ok(report) => {
                answered = true;
                repaired = repaired
                    || report.repaired
                    || report.damaged_files > 0
                    || report.missing_files > 0;
                checkpoint_coded(
                    inner,
                    owner,
                    PostprocessKind::Par2,
                    &source,
                    PostprocessState::Completed,
                    None,
                    Outcome::new(
                        codes::PAR2_REPAIRED,
                        &[
                            ("repaired", report.repaired.to_string()),
                            ("damaged", report.damaged_files.to_string()),
                            ("missing", report.missing_files.to_string()),
                        ],
                        format!(
                            "repaired={} damaged={} missing={}",
                            report.repaired, report.damaged_files, report.missing_files
                        ),
                    ),
                )
                .await?;
            }
            Err(error) => {
                ok = false;
                // "Not enough blocks" and "repair failed" are verdicts; an index nobody in
                // the set could read is not, nor is a set outside the limits, and the
                // substitute checks take over.
                answered = answered || error.judges_payload();
                if let Par2Error::NotEnoughBlocks { needed, available } = &error {
                    shortfalls.push(BlockShortfall {
                        index: index.clone(),
                        needed: *needed,
                        available: *available,
                    });
                    // A gap is the one outcome a person can be told something useful about,
                    // in their own language and with the two numbers that decide it.
                    checkpoint_coded(
                        inner,
                        owner,
                        PostprocessKind::Par2,
                        &source,
                        PostprocessState::Failed,
                        None,
                        Outcome {
                            code: NOT_ENOUGH_BLOCKS,
                            params: [
                                ("needed".to_owned(), needed.to_string()),
                                ("available".to_owned(), available.to_string()),
                            ]
                            .into_iter()
                            .collect(),
                            message: Some(truncate(error.to_string())),
                        },
                    )
                    .await?;
                    continue;
                }
                let outcome = match &error {
                    Par2Error::LimitsExceeded(reason) => Outcome::detailed(LIMITS_EXCEEDED, reason),
                    _ => Outcome::detailed(
                        codes::PAR2_FAILED,
                        par2_message(&error, candidates.len()),
                    ),
                };
                checkpoint_coded(
                    inner,
                    owner,
                    PostprocessKind::Par2,
                    &source,
                    PostprocessState::Failed,
                    None,
                    outcome,
                )
                .await?;
            }
        }
    }
    Ok(Par2Outcome {
        ok,
        answered,
        shortfalls,
        repaired,
    })
}

/// Whether a completed PAR2 step found anything to repair, read back from the parameters its
/// outcome was recorded with. A step without them says nothing, which counts as a repair.
fn step_repaired(step: &PostprocessStep) -> bool {
    let value = |name: &str| step.params.get(name).map(String::as_str);
    value("repaired") != Some("false")
        || value("damaged").is_none_or(|count| count != "0")
        || value("missing").is_none_or(|count| count != "0")
}

/// Failure text for a step row, naming how many members of the set were tried.
fn par2_message(error: &Par2Error, tried: usize) -> String {
    match error {
        Par2Error::IndexUnreadable(_) => {
            format!("{error}; none of the {tried} file(s) of this set could be read as an index")
        }
        _ => error.to_string(),
    }
}

/// The files of every recovery set among `files`, which are what [`delete_sets`] removes.
pub(crate) fn set_files(files: &[PathBuf]) -> impl Iterator<Item = PathBuf> {
    files
        .iter()
        .filter(|path| is_main_par2(path))
        .flat_map(move |index| par2_set(index, files))
}

/// Removes the PAR2 recovery set of every main index, once unpacking has succeeded.
///
/// Deliberately not part of [`run`]. PAR2 verification happens before extraction, so deleting
/// the recovery data there would leave a package whose unpack then failed — wrong password, a
/// missing tool — with nothing left to repair from and no second attempt possible. Here the
/// data has already done its job.
///
/// What was unpacked, and in a package that was `repaired` every file, is synced first; where that
/// fails the sets stay (RD-1650-25). `Stopped` when a stop came in between.
pub(crate) async fn delete_sets(
    run: &Run<'_>,
    steps: &[PostprocessStep],
    repaired: bool,
) -> Result<StepEnd> {
    let (inner, owner, files) = (run.inner, run.owner.as_str(), &run.files);
    let mut left = Vec::new();
    for index in files.iter().filter(|path| is_main_par2(path)) {
        let source = path_string(index)?;
        if find_step(steps, PostprocessKind::DeletePar2, &source)
            .is_none_or(|step| step.state != PostprocessState::Completed)
        {
            left.push((index, source));
        }
    }
    if left.is_empty() {
        return Ok(StepEnd::Done);
    }
    crate::steps::stage(inner, owner, rd_core::PostprocessStage::DeletingPar2, None).await?;
    let going: Vec<PathBuf> = set_files(files).collect();
    let secured = sync_job::secure_package(run, repaired, &going).await?;
    if matches!(secured, Secured::Stopped) {
        return Ok(StepEnd::Stopped);
    }
    for (index, source) in left {
        checkpoint(
            inner,
            owner,
            PostprocessKind::DeletePar2,
            &source,
            PostprocessState::Running,
            None,
            None,
        )
        .await?;
        let (state, outcome) = match &secured {
            Secured::Failed(detail) => (PostprocessState::Failed, sync_job::kept(detail)),
            _ => match remove_set(index, files).await {
                Ok(removed) => {
                    // A stop here finds the set gone and its step open; the next start closes it
                    // (recovery matrix).
                    rd_core::failpoint!("postprocess.after_par2_deleted", || anyhow::anyhow!(
                        "crash point"
                    ));
                    (PostprocessState::Completed, removed_outcome(removed))
                }
                Err(detail) => (
                    PostprocessState::Failed,
                    Outcome::detailed(codes::DELETE_FAILED, detail),
                ),
            },
        };
        let failed = state == PostprocessState::Failed;
        checkpoint_coded(
            inner,
            owner,
            PostprocessKind::DeletePar2,
            &source,
            state,
            None,
            outcome,
        )
        .await?;
        if failed && matches!(secured, Secured::Done) {
            return Ok(StepEnd::Failed);
        }
    }
    Ok(StepEnd::Done)
}

/// Closes the steps of sets a stop came right after the deletion of: they were begun, and the main
/// index, which goes last, is gone (RD-1650-31). `finished` are the package's downloads, there or
/// not. A folder that cannot be reached says nothing about what is in it.
pub(crate) async fn close_deleted(
    inner: &Inner,
    owner: &str,
    directory: &Path,
    finished: &[PathBuf],
) -> Result<()> {
    for step in inner.database.list_postprocess_steps(owner).await? {
        let open = matches!(
            step.state,
            PostprocessState::Queued | PostprocessState::Running
        );
        if step.kind != PostprocessKind::DeletePar2 || !open || step.started_at.is_none() {
            continue;
        }
        let set = par2_set(Path::new(&step.source_path), finished);
        if sync_job::all_gone(directory, set.clone()).await? {
            checkpoint_coded(
                inner,
                owner,
                step.kind,
                &step.source_path,
                PostprocessState::Completed,
                None,
                removed_outcome(set.len()),
            )
            .await?;
        }
    }
    Ok(())
}

fn removed_outcome(count: usize) -> Outcome<'static> {
    let message = format!("removed={count}");
    Outcome::new(
        codes::PAR2_REMOVED,
        &[("count", count.to_string())],
        message,
    )
}

/// Deletes the set of `index`; how many files went, or which one did not and why. The index goes
/// last: while it is there, a stopped deletion is planned again.
async fn remove_set(index: &Path, files: &[PathBuf]) -> std::result::Result<usize, String> {
    let mut removed = 0;
    let mut set = par2_set(index, files);
    set.sort_by_key(|path| path == index);
    for path in set {
        match tokio::fs::remove_file(&path).await {
            Ok(()) => removed += 1,
            // Already gone is the outcome we wanted, not a failure.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{}: {error}", path.display())),
        }
    }
    Ok(removed)
}
