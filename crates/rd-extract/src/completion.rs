//! Who asks for a package's pipeline without a person: the completion listener once its last
//! file settled or its last unfinished one was removed, and the start for what a stop left.

use anyhow::Result;
use rd_core::{
    DownloadFile, DownloadState, EventEnvelope, EventKind, PackageId, PackageState,
    PostprocessState, PostprocessStep,
};

use crate::{ExtractionService, ExtractionTrigger};

impl ExtractionService {
    /// Re-queues packages whose pipeline was interrupted, and looks in the background for the
    /// ones a stop kept from being asked for at all.
    ///
    /// A package still recorded as `Postprocessing` is one: nothing is running at startup, so that
    /// state can only have been left behind by an interrupted run. A queued step is the other sign,
    /// of a package that is neither finished nor failed: those two were not interrupted, and a
    /// failed one waits for a person (RD-1650-31). Without the state, a package killed between re-queueing its PAR2 volumes and
    /// recording the wait (RD-107-04) would keep downloading them and then have nobody left to
    /// ask for the repair.
    ///
    /// A package that settled and was still waiting for its turn shows neither: the queue of
    /// jobs is in memory only (RD-1620-11). Those are found by [`Self::sweep_settled_packages`],
    /// not awaited here: more of them than the queue holds would keep the start waiting for the
    /// first ones to be unpacked.
    pub async fn recover(&self) -> Result<()> {
        for package in self.inner.database.list_packages().await? {
            let steps = self
                .inner
                .database
                .list_postprocess_steps(&package.id.to_string())
                .await?;
            let queued = steps
                .iter()
                .any(|step| step.state == PostprocessState::Queued);
            if package.state == PackageState::Postprocessing
                || (queued && !has_begun(package.state))
            {
                self.request(package.id, ExtractionTrigger::Auto).await?;
            }
        }
        let service = self.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = service.inner.shutdown.cancelled() => {}
                swept = service.sweep_settled_packages() => {
                    if let Err(error) = swept {
                        tracing::warn!(%error, "packages waiting for post-processing were not looked for");
                    }
                }
            }
        });
        Ok(())
    }

    pub(crate) async fn listen_for_completions(self) {
        let mut events = self.inner.database.subscribe();
        loop {
            let event = tokio::select! {
                () = self.inner.shutdown.cancelled() => return,
                event = events.recv() => match event {
                    Ok(event) => event,
                    // The missed events may have been the last completion of a package, and
                    // nothing else would ever ask for its post-processing: `recover()` only
                    // runs at start-up. So the packages are looked at once instead
                    // (audit 1.9.1, INTAKE-04).
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                        tracing::warn!(missed, "event bus lagged; checking every unsettled package");
                        if let Err(error) = self.sweep_settled_packages().await {
                            tracing::warn!(%error, "post-processing sweep after a lag failed");
                        }
                        continue;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                },
            };
            if event.kind == EventKind::DownloadState && event.payload["removed"] == true {
                self.on_downloads_removed(&event).await;
                continue;
            }
            if event.kind != EventKind::DownloadState
                || !matches!(
                    event.payload.get("state").and_then(|value| value.as_str()),
                    // Seeding torrents have a complete payload, so postprocessing starts
                    // while they keep uploading. A mirror standing down is the last thing
                    // that can settle a package, so it has to wake the check too — without
                    // it the pipeline waits for an event that will never come.
                    Some("completed" | "seeding" | "failed" | "blocked" | "cancelled" | "skipped")
                )
            {
                continue;
            }
            let Some(download_id) = event
                .payload
                .get("download_id")
                .and_then(|value| value.as_str())
                .and_then(|value| value.parse::<rd_core::DownloadId>().ok())
            else {
                continue;
            };
            // Before the settle check: the file that settles a package is never one a direct
            // unpack still has to start with (RD-1100-07).
            if event.payload.get("state").and_then(|value| value.as_str()) == Some("completed") {
                crate::direct_unpack::on_volume_completed(&self.inner, download_id).await;
            }
            if let Err(error) = self.on_download_finished(download_id).await {
                tracing::debug!(%error, "post-processing trigger check failed");
            }
        }
    }

    /// Requests the pipeline once every file of the package reached a terminal state
    /// and at least one file completed.
    async fn on_download_finished(&self, download_id: rd_core::DownloadId) -> Result<()> {
        let Some(download) = self.inner.database.get_download(download_id).await? else {
            return Ok(());
        };
        let Some(package) = self.inner.database.get_package(download.package_id).await? else {
            return Ok(());
        };
        self.request_if_settled(&package).await
    }

    /// Looks at the packages that lost a file and are still there: it may have been the last one
    /// they were waiting for, and a removal moves no other file whose event would ask
    /// (RD-1620-11).
    async fn on_downloads_removed(&self, event: &EventEnvelope) {
        let packages = event.payload["package_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|id| id.as_str()?.parse::<PackageId>().ok());
        for package_id in packages {
            if let Err(error) = self.request_if_waiting(package_id).await {
                tracing::debug!(%package_id, %error, "post-processing check after a removal failed");
            }
        }
    }

    /// Runs [`Self::request_if_waiting`] for every package — what a lagged event bus or a
    /// restart may have hidden.
    ///
    /// One package that cannot be looked at does not end the sweep: the ones after it may be
    /// exactly what the lag hid (audit 1.9.1, RA-IN-05).
    pub(crate) async fn sweep_settled_packages(&self) -> Result<()> {
        for package in self.inner.database.list_packages().await? {
            if let Err(error) = self.request_if_waiting(package.id).await {
                tracing::warn!(package_id = %package.id, %error, "post-processing sweep skipped a package");
            }
        }
        Ok(())
    }

    /// [`Self::request_if_settled`] for a package no file of which has just finished, so that
    /// being settled is not reason enough: it may have been through the pipeline long ago, and
    /// what that made of it is not to be made again.
    async fn request_if_waiting(&self, package_id: PackageId) -> Result<()> {
        let database = &self.inner.database;
        // Read now rather than taken from a list: a sweep takes its time, and the listener is
        // at work beside it.
        let Some(package) = database.get_package(package_id).await? else {
            return Ok(());
        };
        if has_begun(package.state) {
            return Ok(());
        }
        let files = database.downloads_for_package(package_id).await?;
        if mirror_takes_over(&files) {
            return Ok(());
        }
        let steps = database
            .list_postprocess_steps(&package_id.to_string())
            .await?;
        if already_processed(&steps, &files) {
            return Ok(());
        }
        self.request_if_settled(&package).await
    }

    /// Requests the pipeline for `package` once [`ready_for_postprocess`] says its files are
    /// there, unless post-processing already started or ended.
    async fn request_if_settled(&self, package: &rd_core::DownloadPackage) -> Result<()> {
        if has_begun(package.state) {
            return Ok(());
        }
        let siblings = self
            .inner
            .database
            .downloads_for_package(package.id)
            .await?;
        if !ready_for_postprocess(package.kind, &siblings) {
            return Ok(());
        }
        // A blocked file of a Usenet set counts as lost, which PAR2 may make good. One that is
        // complete and waits for an answer about its name is not lost (RD-1620-24); the answer
        // moves the row, whose next event asks again.
        if self
            .inner
            .database
            .waits_for_collision_answer(&siblings)
            .await?
        {
            return Ok(());
        }
        self.request(package.id, ExtractionTrigger::Auto).await
    }
}

/// Whether post-processing already started or ended, or the package was given up.
const fn has_begun(state: PackageState) -> bool {
    matches!(
        state,
        PackageState::Postprocessing | PackageState::Completed | PackageState::Failed
    )
}

/// Whether the pipeline has been through these files: its steps all ended, and no file finished
/// after the last of them did.
///
/// The package state does not say so on its own. A processed package with a cancelled or failed
/// file goes back to `queued` when one of its rows moves or is removed.
fn already_processed(steps: &[PostprocessStep], files: &[DownloadFile]) -> bool {
    let Some(last) = steps.iter().map(|step| step.updated_at).max() else {
        return false;
    };
    steps.iter().all(|step| {
        !matches!(
            step.state,
            PostprocessState::Queued | PostprocessState::Running
        )
    }) && files
        .iter()
        .filter(|file| file.state == DownloadState::Completed)
        .all(|file| file.updated_at <= last)
}

/// Whether a mirror is about to be queued: every link left of its group stood down, so the one
/// that had the turn was removed and the scheduler gives it to the next.
fn mirror_takes_over(files: &[DownloadFile]) -> bool {
    files
        .iter()
        .filter_map(|file| file.mirror_group.as_ref())
        .any(|group| {
            files
                .iter()
                .filter(|file| file.mirror_group.as_ref() == Some(group))
                .all(|file| file.state == DownloadState::Skipped)
        })
}

// The rule lives in rd-core since the scheduler asks it too (RD-1290-01).
pub(crate) use rd_core::{parts_missing, ready_for_postprocess};
