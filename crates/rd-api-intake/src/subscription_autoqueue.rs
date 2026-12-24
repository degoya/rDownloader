//! Completes the AutoQueue path of a subscription (RD-091).
//!
//! A subscription in `AutoQueue` mode marks its accepted items `Queued` and hands their links
//! to the ordinary LinkGrabber intake — deliberately the same path a pasted link takes. What
//! was missing is the step after that: nothing ever promoted the checked candidates into the
//! download queue, so an auto-queue subscription reported "queued" while its links sat in the
//! LinkGrabber for good.
//!
//! This is driven from here rather than from `SubscriptionService` because enqueuing needs the
//! full [`AppState`], which is assembled after the poller exists.
//!
//! Restart behaviour: a batch whose check was still running when the service stopped is not
//! promoted afterwards. Its links stay visible in the LinkGrabber and can be added by hand —
//! the same place they would have been had the check never finished.

use crate::AppState;

/// Watches finished link checks and enqueues the ones an auto-queue subscription submitted.
///
/// Ends when the check service's sender is dropped, which happens with the application state.
pub fn start(state: AppState) {
    let mut completed = state.intake.link_check.follow_completed();
    rd_api_core::background::supervised("subscription_autoqueue", async move {
        loop {
            let batch_id = match completed.recv().await {
                Ok(batch_id) => batch_id,
                // Lagged: batches were checked faster than this task read them, by more than
                // the check service keeps for a catch-up (a smaller burst is replayed,
                // CORE-01). The lost ones stay in the LinkGrabber rather than being guessed at.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                    tracing::warn!(
                        missed,
                        "auto-queue watcher fell behind beyond the kept batches; those batches stay in the LinkGrabber"
                    );
                    continue;
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            };
            if let Err(error) = promote(&state, batch_id).await {
                tracing::warn!(%batch_id, %error, "auto-queue enqueue failed");
            }
        }
    });
}

/// Enqueues every package of `batch_id`, if it came from an auto-queue subscription.
async fn promote(state: &AppState, batch_id: rd_core::BatchId) -> anyhow::Result<()> {
    let Some(batch) = state.database.collector_batch(batch_id).await? else {
        return Ok(());
    };
    if batch.source != rd_core::IngressSource::Subscription {
        return Ok(());
    }
    // The batch records which subscription submitted it by name; only that subscription's
    // current mode decides, so switching a subscription back to review takes effect at once.
    let Some(label) = batch.source_label.as_deref() else {
        return Ok(());
    };
    let auto_queue = state
        .database
        .list_subscriptions()
        .await?
        .into_iter()
        .any(|subscription| {
            subscription.name == label && subscription.mode == rd_core::SubscriptionMode::AutoQueue
        });
    if !auto_queue {
        return Ok(());
    }

    let packages: Vec<rd_core::CollectorPackageId> = {
        let mut seen = Vec::new();
        for candidate in state.database.batch_candidates(batch_id).await? {
            if let Some(package_id) = candidate.package_id
                && !seen.contains(&package_id)
            {
                seen.push(package_id);
            }
        }
        seen
    };
    for package_id in packages {
        let Some(only) = without_refused(state, package_id).await? else {
            continue;
        };
        match crate::collector_enqueue::enqueue_package(state, package_id, false, only).await {
            Ok(outcome) => tracing::info!(
                subscription = %label,
                package = %outcome.package.name,
                "auto-queue subscription enqueued a package"
            ),
            // One unusable package must not stop the rest of the batch: a release whose links
            // all went offline between the check and here is ordinary, not an error worth
            // abandoning the poll for.
            Err(error) => tracing::warn!(
                subscription = %label,
                %package_id,
                error = %error.message(),
                "auto-queue package could not be enqueued"
            ),
        }
    }
    Ok(())
}

/// Which links of a package go into the queue: `Some(None)` is the whole package, as ever, and
/// `None` says there is nothing to queue.
///
/// An entry its subscription may not reach stays in the LinkGrabber with its reason, where a
/// person finds it, instead of failing in the queue for the same one (RD-1660-04). The rest is
/// then named link by link, without the ones a filter hid, which a claim of the whole package
/// leaves behind too.
async fn without_refused(
    state: &AppState,
    package_id: rd_core::CollectorPackageId,
) -> anyhow::Result<Option<Option<Vec<rd_core::CandidateId>>>> {
    let refused = |candidate: &rd_core::LinkCandidate| {
        candidate.error_code.as_deref()
            == Some(rd_api_core::link_check_service::CODE_CHECK_INTERNAL_ADDRESS)
    };
    let candidates = state.database.candidates_of_packages(&[package_id]).await?;
    if !candidates.iter().any(refused) {
        return Ok(Some(None));
    }
    let rest: Vec<_> = candidates
        .iter()
        .filter(|candidate| !refused(candidate) && candidate.hidden_by_filter.is_none())
        .map(|candidate| candidate.id)
        .collect();
    Ok((!rest.is_empty()).then_some(Some(rest)))
}
