//! Queueing a hand-over's packages once their links are checked (RD-1210-01, RD-1540-04).
//!
//! An imported link file, and a link hand-over that asks for it, may go straight on into the
//! download list. The links still take the ordinary road — the blocklist, the online check, the
//! routing rules — and a package is only queued once its check has finished, through the same
//! enqueue a click in the LinkGrabber runs: a package that is still being checked refuses the
//! enqueue, so waiting is the only honest order. Nothing is kept across a restart: a package
//! whose check outlives the service, or this wait, stays in the LinkGrabber, where it would have
//! been without the option.

use std::{collections::HashSet, time::Duration};

use rd_api_core::link_check_service::CompletedBatches;
use rd_core::{BatchId, CandidateId, CollectorPackage, CollectorPackageId, LinkCandidate};
use tokio::sync::broadcast::error::RecvError;

use crate::AppState;

/// How long the hand-over waits for its check before leaving the packages to the LinkGrabber.
const WAIT_LIMIT: Duration = Duration::from_secs(30 * 60);

/// What a checked hand-over queues.
pub(crate) enum Take {
    /// The imported container's packages, every link the enqueue takes (RD-1210-01).
    Packages(Vec<CollectorPackageId>),
    /// The links of these batches that came out of the check `online` and need no choice, each
    /// with the package it ended up in after the regrouping (RD-1540-04). The rest stays in the
    /// LinkGrabber for review.
    OnlineLinks { start_paused: bool },
}

/// Queues an imported container's `packages` once the check of every batch they belong to has
/// finished.
///
/// `completed` must be followed before the import starts its check, or a fast check is over
/// before anybody listens.
pub(crate) fn packages_after_check(
    state: AppState,
    completed: CompletedBatches,
    packages: &[CollectorPackage],
) {
    let batches: HashSet<BatchId> = packages.iter().map(|package| package.batch_id).collect();
    let packages = packages.iter().map(|package| package.id).collect();
    after_check(state, completed, batches, Take::Packages(packages));
}

/// Queues what `take` names once the check of every one of `batches` has finished; the one
/// follower of both ways in. `completed` must be followed before the check starts.
pub(crate) fn after_check(
    state: AppState,
    completed: CompletedBatches,
    batches: HashSet<BatchId>,
    take: Take,
) {
    tokio::spawn(async move {
        match tokio::time::timeout(WAIT_LIMIT, checked(completed, batches.clone())).await {
            Ok(true) => {}
            Ok(false) | Err(_) => {
                tracing::warn!(
                    batches = batches.len(),
                    "a hand-over's check did not finish in time; its packages stay in the LinkGrabber"
                );
                return;
            }
        }
        let Some((packages, start_paused)) = chosen(&state, take, &batches).await else {
            return;
        };
        for (package_id, only) in packages {
            if let Err(error) =
                crate::collector_enqueue::enqueue_package(&state, package_id, start_paused, only)
                    .await
            {
                // One package whose links all went offline must not keep the others back.
                tracing::warn!(
                    %package_id,
                    error = %error.message(),
                    "a handed-over package could not be queued"
                );
            }
        }
    });
}

/// The packages `take` names, each with the links to queue (`None`: what the enqueue takes),
/// and whether they start paused; `None` when the links cannot be read.
async fn chosen(
    state: &AppState,
    take: Take,
    batches: &HashSet<BatchId>,
) -> Option<(Vec<(CollectorPackageId, Option<Vec<CandidateId>>)>, bool)> {
    match take {
        Take::Packages(packages) => Some((
            packages
                .into_iter()
                .map(|package| (package, None))
                .collect(),
            false,
        )),
        Take::OnlineLinks { start_paused } => match state.database.list_candidates().await {
            Ok(candidates) => Some((
                online_links(&candidates, batches)
                    .into_iter()
                    .map(|(package, links)| (package, Some(links)))
                    .collect(),
                start_paused,
            )),
            Err(error) => {
                tracing::warn!(%error, "a hand-over's links could not be read; they stay in the LinkGrabber");
                None
            }
        },
    }
}

/// The links of `batches` a hand-over queues by itself, by package in the LinkGrabber's order:
/// `online` (checked, or unknown, which is stored as online), not hidden by a LinkFilter rule and,
/// for a media link, with a format chosen. A duplicate, an offline or unsupported link, an error
/// and a page that answered with markup are all states of their own and stay, as does every
/// link of another hand-over, whichever package it shares.
fn online_links(
    candidates: &[LinkCandidate],
    batches: &HashSet<BatchId>,
) -> Vec<(CollectorPackageId, Vec<CandidateId>)> {
    let mut packages: Vec<(CollectorPackageId, Vec<CandidateId>)> = Vec::new();
    for candidate in candidates {
        let Some(package_id) = candidate.package_id else {
            continue;
        };
        if !batches.contains(&candidate.batch_id)
            || candidate.state != rd_core::LinkCandidateState::Online
            || candidate.hidden_by_filter.is_some()
            || crate::collector_enqueue::lacks_media_selection(candidate)
        {
            continue;
        }
        match packages.iter_mut().find(|(id, _)| *id == package_id) {
            Some((_, links)) => links.push(candidate.id),
            None => packages.push((package_id, vec![candidate.id])),
        }
    }
    packages
}

/// Whether every batch's check was announced; `false` when the announcements were lost.
async fn checked(mut completed: CompletedBatches, mut open: HashSet<BatchId>) -> bool {
    while !open.is_empty() {
        match completed.recv().await {
            Ok(batch) => {
                open.remove(&batch);
            }
            // Ids no longer kept may have been ours; guessing would queue a package mid-check.
            Err(RecvError::Lagged(_) | RecvError::Closed) => return false,
        }
    }
    true
}

#[cfg(test)]
#[path = "container_enqueue_tests.rs"]
mod tests;
