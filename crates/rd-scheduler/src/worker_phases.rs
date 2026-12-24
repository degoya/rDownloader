//! The phases of [`super::run`], each ending the run where the original ended it.
//!
//! A phase answers [`ControlFlow::Break`] when it has already recorded how this attempt ended
//! -- stopped, failed, blocked, adopted -- and `run` then returns `Ok(())` exactly as it did
//! when the code stood inline; [`ControlFlow::Continue`] carries what the next phase needs.

use std::{
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result};
use rd_core::{ContentTransform, DownloadFile, DownloadState, Failure, FailureKind, TransformKey};
use rd_files::StorageRoot;
use rd_http::{
    ChunkSpec, ProbeResult, StreamTransform, TransformCheckpoint, TransformPlan, plan_chunks,
};

use super::{to_persisted, transition_stopped, validators_changed};
use crate::{
    BlockReason, SchedulerHandle,
    failures::{record_error, size_mismatch},
    finish::{adopt_existing_final, current_destination, promote, remove_if_empty, verify_part},
};

/// A phase's answer: `Break` once the attempt's outcome is recorded, `Continue` otherwise.
pub(super) type Step<T> = Result<ControlFlow<(), T>>;

/// Records the stop the cancellation asked for and ends the run.
pub(super) async fn stopped<T>(scheduler: &SchedulerHandle, file: &DownloadFile) -> Step<T> {
    transition_stopped(scheduler, file)
        .await
        .map(ControlFlow::Break)
}

/// Records `failure` on the download and ends the run.
pub(super) async fn recorded<T>(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    failure: Failure,
) -> Step<T> {
    record_error(scheduler, file, failure)
        .await
        .map(ControlFlow::Break)
}

/// Checks the probe against what the hoster announced and what an earlier attempt recorded,
/// and plans or reloads the chunks. Answers the size the transfer works with and the chunks.
pub(super) async fn plan_transfer(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    probe_result: &ProbeResult,
    resolved_size: Option<rd_core::ByteCount>,
) -> Step<(Option<u64>, Vec<ChunkSpec>)> {
    // The size the hoster announced for this file: what the resolver just read off the link
    // page, else what the online check recorded when the link was added. It is the only signal
    // that outlives a transfer which otherwise succeeds -- 1150 bytes fetched for a 405 MB
    // release completed, was checksummed, and showed a green tick (RD-109-36). Once the first
    // probe has run, `total_bytes` holds that probe's own number, so a later attempt compares a
    // value with itself and the rule cannot fire twice on the same evidence.
    let announced_size = resolved_size
        .or(file.total_bytes)
        .map(rd_core::ByteCount::get);
    if let (Some(announced), Some(offered)) = (announced_size, probe_result.total_bytes)
        && rd_http::contradicts_announced_size(announced, offered)
    {
        return recorded(scheduler, file, size_mismatch(announced, offered)).await;
    }
    let total_bytes = probe_result.total_bytes.or(announced_size);
    let mut transfer = scheduler.database.load_transfer(file.id).await?;
    let mut committed = transfer
        .chunks
        .iter()
        .any(|chunk| chunk.committed > chunk.start);
    // A file moved to another account since its bytes were written (RD-1540-01): the switch
    // dropped the former address's validators, so only the size is compared, and a different
    // size starts the file over on the new account instead of blocking it.
    if scheduler.take_account_switch(file.id)
        && committed
        && validators_changed(&transfer, probe_result)
    {
        // The rows before the file, as everywhere (`part_progress.rs`).
        scheduler.database.reset_transfer(file.id).await?;
        crate::failures::discard_partial_data(scheduler, file).await;
        transfer = scheduler.database.load_transfer(file.id).await?;
        committed = false;
    }
    // What a broken connection left is worth no question: it starts over (RD-1650-18).
    if committed
        && (validators_changed(&transfer, probe_result) || !probe_result.accepts_ranges)
        && crate::part_progress::start_over_kept(scheduler, file).await?
    {
        transfer = scheduler.database.load_transfer(file.id).await?;
        committed = false;
    }
    // Nor is it continued where nothing says that the server still has the same file.
    if committed
        && !crate::part_progress::continuation_proven(
            file.expected_checksum.is_some(),
            &transfer,
            probe_result.etag.as_deref(),
            probe_result.last_modified.as_deref(),
        )
        && crate::part_progress::give_up_kept(scheduler, file).await?
    {
        transfer = scheduler.database.load_transfer(file.id).await?;
        committed = transfer
            .chunks
            .iter()
            .any(|chunk| chunk.committed > chunk.start);
    }
    // Named causes, not a bare `Blocked`: these two must survive a storage release untouched.
    // Restarting a transfer whose ETag moved writes a different file's bytes over confirmed
    // ones, which is the whole reason it is stopped here.
    if committed && validators_changed(&transfer, probe_result) {
        scheduler
            .database
            .block_download(file.id, BlockReason::ValidatorsChanged.as_str())
            .await?;
        return Ok(ControlFlow::Break(()));
    }
    if committed && !probe_result.accepts_ranges {
        scheduler
            .database
            .block_download(file.id, BlockReason::RangesRefused.as_str())
            .await?;
        return Ok(ControlFlow::Break(()));
    }

    let chunks = if transfer.chunks.is_empty() || !committed {
        let budget = scheduler.chunk_budget(&probe_result.final_url);
        let budget = scheduler.plugin_chunk_budget(file, budget).await?;
        // The account's share of its free connections, once its limit is known (RD-1600-09).
        let budget = match file.account_id {
            Some(account) => scheduler.account_connections.share(account, budget),
            None => budget,
        };
        let planned = plan_chunks(total_bytes, probe_result.accepts_ranges, budget);
        let persisted = planned.iter().map(to_persisted).collect::<Vec<_>>();
        scheduler
            .database
            .prepare_transfer(
                file.id,
                total_bytes,
                probe_result.etag.clone(),
                probe_result.last_modified.clone(),
                persisted,
            )
            .await?;
        planned
    } else {
        transfer
            .chunks
            .iter()
            .map(|chunk| ChunkSpec {
                id: chunk.id,
                start: chunk.start,
                end: chunk.end,
                committed: chunk.committed,
            })
            .collect()
    };
    if let Some(account) = file.account_id {
        let open = chunks.iter().filter(|chunk| !chunk.is_complete()).count();
        scheduler.account_connections.opened(account, file.id, open);
    }
    Ok(ControlFlow::Continue((total_bytes, chunks)))
}

/// Where one attempt writes: the package folder, its staging directory, the part file and
/// the final path.
pub(super) struct Destination {
    pub(super) root: StorageRoot,
    pub(super) staging: PathBuf,
    pub(super) part_path: PathBuf,
    pub(super) final_path: PathBuf,
    /// The recorded progress was given up, because the part file no longer held it: the chunks
    /// planned before are void and have to be planned again.
    pub(super) restarted: bool,
}

/// Creates the staging directory, adopts a file an earlier run already put in place, checks
/// the capacity and moves the download to `Downloading`.
pub(super) async fn prepare_destination(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    total_bytes: Option<u64>,
) -> Step<Destination> {
    // Asked again: resolving the link may have taken minutes (RD-1640-08).
    if let Some(failure) = scheduler.waits_for_drive(file).await? {
        return recorded(scheduler, file, failure).await;
    }
    let package = scheduler
        .database
        .get_package(file.package_id)
        .await?
        .context("download package not found")?;
    let root = StorageRoot::download_destination(&package.destination).await?;
    let staging = root.resolve(Path::new(".rdownloader"))?;
    tokio::fs::create_dir_all(&staging).await?;
    let part_path = staging.join(format!("{}.part", file.id));
    // A previous run may have got the file into its final place and stopped before recording
    // it (`scheduler.before_promote`). Adopting it is the difference between finishing and
    // fetching the whole thing again to file it next to itself as `name (1).ext`.
    if adopt_existing_final(
        scheduler,
        file,
        root.path(),
        &staging,
        &part_path,
        total_bytes,
    )
    .await?
    {
        return Ok(ControlFlow::Break(()));
    }
    // Only now, since a missing part file is also what an interrupted promotion leaves.
    let restarted = crate::part_progress::settle_part(scheduler, file, &part_path).await?;
    // The collision policy decides the name before a byte is fetched (RD-150-01): a `skip`,
    // an `ask` or a `compare` that can adopt the existing file ends the attempt right here.
    let ControlFlow::Continue(final_path) =
        crate::collision::before_transfer(scheduler, file, root.path(), &part_path, total_bytes)
            .await?
    else {
        return Ok(ControlFlow::Break(()));
    };
    // The same policy every other runner passes through; an insufficient root is blocked
    // instead of letting the transfer fail on a write halfway through.
    let committed = if restarted {
        0
    } else {
        file.committed_bytes.get()
    };
    let remaining = total_bytes.map(|total| total.saturating_sub(committed));
    if !scheduler
        .ensure_capacity(root.path().to_string_lossy().as_ref(), remaining)
        .await?
    {
        scheduler
            .database
            .block_download(file.id, BlockReason::Capacity.as_str())
            .await?;
        return Ok(ControlFlow::Break(()));
    }
    scheduler
        .database
        .transition_download(file.id, DownloadState::Downloading)
        .await?;
    Ok(ControlFlow::Continue(Destination {
        root,
        staging,
        part_path,
        final_path,
        restarted,
    }))
}

/// Turns a plugin's transform description into a computable stream transform.
pub(super) async fn prepare_transform(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    transform: Option<(ContentTransform, TransformKey)>,
) -> Step<Option<TransformPlan>> {
    let plan = match transform {
        None => None,
        Some((description, key)) => {
            // The key goes to the vault before the description is computable at all, and the
            // reference it comes back as goes into the description (RD-120-11). `rd-http`
            // refuses a description without one, so this is not a precaution but the step
            // that makes a transformed download possible; the reference is also part of the
            // fingerprint, which is why `adopt_transform_key` hands the *same* one back for
            // the same key rather than minting a fresh one per attempt.
            let description = match scheduler
                .database
                .adopt_transform_key(file.id, key.expose())
                .await
            {
                Ok(Some(reference)) => description.with_key_reference(reference),
                Ok(None) => {
                    return recorded(
                        scheduler,
                        file,
                        rd_core::Failure::coded(
                            rd_core::FailureKind::Permanent,
                            rd_core::CODE_KEY_MISSING,
                            "this installation has no vault to put a transform key in".to_owned(),
                        ),
                    )
                    .await;
                }
                Err(error) => {
                    return recorded(
                        scheduler,
                        file,
                        rd_core::Failure::coded(
                            rd_core::FailureKind::Transient {
                                retry_after_seconds: None,
                            },
                            rd_core::CODE_KEY_MISSING,
                            format!("the transform key could not be put away: {error}"),
                        ),
                    )
                    .await;
                }
            };
            let stream = match StreamTransform::new(description, &key) {
                Ok(stream) => stream,
                Err(failure) => return recorded(scheduler, file, failure).await,
            };
            let (fingerprint, macs) = scheduler.database.transform_checkpoint(file.id).await?;
            Some(TransformPlan {
                transform: Arc::new(stream),
                checkpoint: TransformCheckpoint { fingerprint, macs },
            })
        }
    };
    Ok(ControlFlow::Continue(plan))
}

/// Verifies a completely fetched part file and promotes it into the destination that is
/// current now.
pub(crate) async fn finish_download(
    scheduler: &SchedulerHandle,
    file: &DownloadFile,
    root: &StorageRoot,
    staging: &Path,
    part_path: &Path,
    final_path: PathBuf,
) -> Result<()> {
    scheduler
        .database
        .transition_download(file.id, DownloadState::Verifying)
        .await?;
    // The package category may have changed while downloading; finish into the
    // destination that is current now.
    let final_path = match current_destination(scheduler, file).await {
        Ok(Some(destination)) if destination != *root.path() => {
            tokio::fs::create_dir_all(&destination).await?;
            destination.join(&file.file_name)
        }
        _ => final_path,
    };
    let result: Result<()> = async {
        let computed = verify_part(scheduler, file, part_path).await?;
        // Held until the file is in its place: two finishing files must not both find it free.
        let _turn = scheduler.places.turn_for(&final_path).await;
        // The rename takes the file by its name, and its drive may have changed (RD-1630-04).
        crate::part_progress::ensure_own_part(scheduler, file, part_path).await?;
        // The name may have been taken while the transfer ran; the policy is applied again
        // rather than letting the rename replace whatever arrived there in between.
        let ControlFlow::Continue((final_path, overwrite)) = crate::collision::after_transfer(
            scheduler,
            file,
            part_path,
            final_path,
            computed.as_ref(),
        )
        .await?
        else {
            return Ok(());
        };
        // Recorded before the replacement, so no file is overwritten without its record: an
        // audit log that cannot be written stops the overwrite rather than missing it.
        if let Some(overwrite) = overwrite {
            crate::collision::audit_overwrite(scheduler, file, &final_path, overwrite).await?;
        }
        promote(scheduler, file, part_path, &final_path, computed).await?;
        // The replaced file's own download no longer lies there: its index entry would claim
        // this download's bytes carry its digest.
        if overwrite.is_some() {
            scheduler
                .database
                .forget_indexed_path(final_path.to_string_lossy().into_owned(), file.id)
                .await?;
        }
        scheduler.database.clear_collision_prompt(file.id).await?;
        Ok(())
    }
    .await;
    if result.is_ok() {
        remove_if_empty(staging).await;
    }
    match result {
        Ok(()) => Ok(()),
        Err(error) => {
            // The bytes arrived; putting them in place on this machine did not work
            // — a checksum that did not match, a rename that was refused, a
            // destination that filled up. Coded so the mirror group does not read a
            // local obstacle as a reason to go and ask the next hoster.
            let failure = match error.downcast::<Failure>() {
                Ok(stated) => stated,
                Err(local) => Failure::coded(
                    FailureKind::Permanent,
                    crate::mirrors::LOCAL_PROMOTE_CODE,
                    local.to_string(),
                ),
            };
            record_error(scheduler, file, failure).await
        }
    }
}
