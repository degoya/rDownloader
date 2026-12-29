//! The removal without a delay (RD-1730-05): a package goes once nothing runs or is due for it.
//!
//! What may still be due is recorded in four places, and each is asked in the order that leaves
//! no gap between them:
//!
//! 1. **The store**, through its writer (`Database::finished_package_hold`): files, steps, moves,
//!    automation runs, the stop mark. The events of everything it answers for are sent by then.
//! 2. **The event loops** of the automations and the notifications: an event they have not
//!    handled yet is work no table shows. They are waited for once per pass.
//! 3. **The pipeline's own queue** in memory: closed for this package while it is removed.
//! 4. **The store again**, in the transaction that deletes the rows, for what the loops queued
//!    in step 2 and whatever else came in between.
//!
//! A package that stays is asked about again when the next piece of work ends, and every minute.

use rd_core::DownloadPackage;
use rd_db::{FinishedPackage, PackageHold};

use crate::AppState;

/// Removes those of `due` that nothing is left to do for.
pub(super) async fn remove(
    state: &AppState,
    due: Vec<&DownloadPackage>,
    keep_failed: bool,
) -> anyhow::Result<()> {
    let mut free = Vec::new();
    for package in due {
        let Some(completed_at) = package.completed_at else {
            continue;
        };
        let finished = FinishedPackage {
            id: package.id,
            completed_at,
            keep_failed,
        };
        match state.database.finished_package_hold(finished).await? {
            Some(reason) => stays(&finished, reason),
            None => free.push(finished),
        }
    }
    if free.is_empty() {
        return Ok(());
    }
    if !(state.admin.automations.caught_up().await && state.admin.notifications.caught_up().await) {
        tracing::debug!("finished packages stay: their events are not handled yet");
        return Ok(());
    }
    let mut removed = 0_usize;
    for package in free {
        // One package that cannot be removed does not keep the others.
        match remove_one(state, package).await {
            Ok(true) => removed += 1,
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(package_id = %package.id, %error, "a finished package could not be removed");
            }
        }
    }
    if removed > 0 {
        tracing::info!(removed, "finished packages removed");
    }
    Ok(())
}

/// Removes one package; `false` when something still keeps it.
async fn remove_one(state: &AppState, package: FinishedPackage) -> anyhow::Result<bool> {
    // Only a package whose failed files may go is here with one, and its retry may be due
    // without a time on the row yet.
    if !package.keep_failed && state.scheduler.awaits_auto_retry(package.id).await? {
        stays(&package, PackageHold::Retry);
        return Ok(false);
    }
    // Located first: the engine finds a torrent by what its row says.
    let mut torrents = Vec::new();
    for file in state.database.downloads_for_package(package.id).await? {
        torrents.push(state.queue.torrent.locate(file.id).await);
    }
    let removal = async {
        state
            .queue
            .extraction
            .while_idle(package.id, state.database.remove_finished_package(package))
            .await
            .unwrap_or(Ok(Some(PackageHold::Postprocess)))
    };
    let answer = state
        .scheduler
        .remove_finished_package(package.id, removal)
        .await?;
    if let Some(reason) = answer {
        stays(&package, reason);
        return Ok(false);
    }
    for torrent in torrents {
        state.queue.torrent.forget_located(torrent).await;
    }
    Ok(true)
}

fn stays(package: &FinishedPackage, reason: PackageHold) {
    tracing::debug!(package_id = %package.id, %reason, "a finished package stays on the list");
}
