//! Carrying a package's data over to the destination its new category resolved to.

use std::path::{Path, PathBuf};

use anyhow::Result;
use rd_core::{DownloadFile, NzbImportId, PackageId, PackageState};

pub(crate) use self::files::staging_directory;
use self::place::discard_asides;
use crate::{SchedulerHandle, move_turns::Route};

#[path = "control_relocate_files.rs"]
mod files;
#[cfg(test)]
#[path = "control_relocate_gate.rs"]
pub(crate) mod gate;
#[path = "control_relocate_place.rs"]
mod place;

/// How one pass over a recorded move ended.
enum Pass {
    /// The destination changed while it ran: another move is recorded now.
    Again,
    /// Nothing is left to do, or whoever holds the rest asks for the move when it lets go.
    Over,
    /// A drive is missing; [`SchedulerHandle::retry_waiting_moves`] knows.
    Waits,
    /// Something could not be carried over.
    Failed,
}

impl SchedulerHandle {
    /// Carries a package's data over to the destination its new category resolved to.
    ///
    /// Only files that are not transferring right now are moved, each held for the time its own
    /// move takes, so that no attempt starts on it meanwhile (RD-1620-08). A running file keeps writing
    /// into the `.part` it already has open; because the destination is read again at promotion
    /// time, it lands in the new folder by itself when it finishes. The former directory is
    /// therefore swept only once nothing of the package is running any more — which is why this
    /// is called both on the category change and after every completed file.
    ///
    /// Nothing moves while the package's post-processing runs or is about to start: its
    /// archives would be pulled out from under the unpack. The move stays recorded and
    /// [`Self::relocate_after_postprocess`] carries it over once the pipeline ended (RD-1290-01).
    ///
    /// Nothing to do, and no error, when the package has no outstanding move recorded.
    pub async fn relocate_package(&self, package_id: PackageId) -> Result<()> {
        // Called at the end of every attempt: a package without an outstanding move must not
        // wait for a turn, which can be a whole directory's copy across devices. Read again in
        // its turn, since a move recorded in between is carried over by the call that recorded
        // it.
        if self
            .database
            .package_previous_destination(package_id)
            .await?
            .is_none()
        {
            self.drives.move_goes_on(package_id);
            return Ok(());
        }
        // In a task of its own: a caller that goes away, a request whose client hung up, would
        // end this between two steps while the copy it had begun runs on in its thread, and the
        // file would be free to start under it.
        let moving = {
            let scheduler = self.clone();
            async move { scheduler.carry_recorded_moves(package_id).await }
        };
        tokio::spawn(tracing::Instrument::in_current_span(moving))
            .await
            .map_err(|error| anyhow::anyhow!("the package move ended abnormally: {error}"))?
    }

    /// [`Self::relocate_package`] once it is this package's turn.
    async fn carry_recorded_moves(&self, package_id: PackageId) -> Result<()> {
        let _one_move_of_the_package = self.move_turns.packages.turn(package_id).await;
        let ended = self.carry_rounds(package_id).await;
        match &ended {
            Ok(Pass::Waits) => {}
            // Nothing else asks for it again: a finished package has nothing left that runs.
            Ok(Pass::Failed) | Err(_) => self.drives.move_failed(package_id),
            Ok(Pass::Again | Pass::Over) => self.drives.move_goes_on(package_id),
        }
        ended.map(|_| ())
    }

    /// One round carries one recorded move over. A round that ends on a destination the row
    /// no longer names recorded where the data is now, and the next round goes on from
    /// there (RD-1580-11).
    async fn carry_rounds(&self, package_id: PackageId) -> Result<Pass> {
        while let Some(route) = self.move_route(package_id).await? {
            let _one_move_on_the_way = self.move_turns.routes.turn(route.clone()).await;
            // The category may have changed again during the wait: then these are not the
            // drives to wait for any more.
            if self.move_route(package_id).await?.as_ref() != Some(&route) {
                continue;
            }
            let pass = self.relocate_recorded(package_id).await?;
            if !matches!(pass, Pass::Again) {
                return Ok(pass);
            }
        }
        Ok(Pass::Over)
    }

    /// The drives the recorded move of `package_id` reads from and writes to; `None` without one.
    async fn move_route(&self, package_id: PackageId) -> Result<Option<Route>> {
        let former = self
            .database
            .package_previous_destination(package_id)
            .await?;
        let (Some(former), Some(package)) = (former, self.database.get_package(package_id).await?)
        else {
            return Ok(None);
        };
        let to = PathBuf::from(package.destination);
        let mut folders = self
            .move_origins(package_id, PathBuf::from(former), &to)
            .await?;
        folders.push(to);
        let mut route = Route::new();
        for folder in folders {
            route.insert(self.drives.drive_of(&folder).await);
        }
        Ok(Some(route))
    }

    /// Carries the move the row records over, with the turn of the package and of its drives.
    async fn relocate_recorded(&self, package_id: PackageId) -> Result<Pass> {
        let Some(previous) = self
            .database
            .package_previous_destination(package_id)
            .await?
        else {
            return Ok(Pass::Over);
        };
        let Some(package) = self.database.get_package(package_id).await? else {
            return Ok(Pass::Over);
        };
        let from = PathBuf::from(&previous);
        let to = PathBuf::from(&package.destination);
        // The instant the recovery matrix is about: the row already names `to`, and nothing has
        // moved yet. Stopping here is the worst case of the two-phase protocol, so a case can
        // prove the next pass still finds the data under `from` and carries it over.
        rd_core::failpoint!("scheduler.before_package_move", || anyhow::anyhow!(
            "crash point: scheduler.before_package_move"
        ));
        if package.destination.is_empty() {
            self.database
                .clear_package_previous_destination(package_id)
                .await?;
            return Ok(Pass::Over);
        }
        let origins = self.move_origins(package_id, from, &to).await?;
        if origins.is_empty() {
            return self.settled(package_id, package.destination).await;
        }
        if self.move_waits_for_drive(package_id, &origins, &to).await {
            return Ok(Pass::Waits);
        }
        let import_id = package.nzb_import_id;
        let files = self.database.downloads_for_package(package_id).await?;
        // Nothing is due while a file waits for an answer about its name (RD-1620-24).
        if awaits_postprocess(&package, &files)
            && (package.state == PackageState::Postprocessing
                || !self.database.waits_for_collision_answer(&files).await?)
        {
            return Ok(Pass::Over);
        }

        // On record before the first file moves (RD-1580-20): should the destination change while
        // files are on their way and this pass end early, the next one looks here as well.
        self.database
            .record_package_move_target(package_id, package.destination.clone())
            .await?;
        discard_asides(&origins, &to, package_id).await;
        // A file somebody works on is asked about again when that ends; a failed one is not.
        let (mut outstanding, mut failed) = (false, false);
        for listed in files {
            let Some(_hold) = self.hold_for_move(listed.id).await else {
                outstanding = true;
                continue;
            };
            // Read again now that it stands still: since the list was read it may have run,
            // finished or been removed.
            let Some(file) = self.database.get_download(listed.id).await? else {
                continue;
            };
            if file.state.is_working() {
                outstanding = true;
                continue;
            }
            #[cfg(test)]
            self.move_gate.pass(file.id).await;
            // Before each of them: the one before may have taken an hour.
            if self.move_waits_for_drive(package_id, &origins, &to).await {
                return Ok(Pass::Waits);
            }
            if let Err(error) = self.relocate_file(&file, &origins, &to, import_id).await {
                failed = true;
                tracing::warn!(
                    download_id = %file.id,
                    %error,
                    "file was not carried over to the new category directory"
                );
            }
            // One file is in `to`, the rest is where it was: the state a second change of the
            // category must not lose track of.
            rd_core::failpoint!("scheduler.after_package_file_moved", || anyhow::anyhow!(
                "crash point: scheduler.after_package_file_moved"
            ));
        }
        // Looked for once more: a drive that went while the files were on their way failed the
        // move of one, or left an empty folder that looks like one with nothing to carry.
        if self.move_waits_for_drive(package_id, &origins, &to).await {
            return Ok(Pass::Waits);
        }
        if failed {
            return Ok(Pass::Failed);
        }
        if outstanding {
            return Ok(Pass::Over);
        }
        // Only the files the database knows about were moved above, and only from the top
        // level. Extracted output has no download row at all — it is found by walking the
        // directory — and archive parts in a subfolder were never descended into, so both
        // stayed behind while the package record claimed to have moved. Carry the rest over,
        // but only out of a directory that belongs to this package alone. Two packages of one
        // name share their folder: the other one's files are not this move's (RD-1540-05).
        for from in &origins {
            if owns_directory(from, &to, &self.config.downloads_directory)
                && !self
                    .shares_directory(package_id, &from.to_string_lossy())
                    .await?
            {
                failed |= !self.carry_over_remaining(package_id, from, &to).await;
            }
            sweep_former_directory(from, &to, &self.config.downloads_directory, import_id).await;
        }
        // Settled now, what stayed behind would be in a folder no row names.
        if failed {
            return Ok(Pass::Failed);
        }
        // The data is in `to` and the record still names the former folder: stopping here must leave a
        // move the next pass ends without moving anything a second time.
        rd_core::failpoint!("scheduler.before_package_move_settled", || anyhow::anyhow!(
            "crash point: scheduler.before_package_move_settled"
        ));
        self.settled(package_id, package.destination).await
    }

    /// Ends the move that brought the data to `reached`. The record is cleared only while the
    /// row still names `reached`: a category changed while the move ran wrote a new destination
    /// and kept the record of the old folder, which this move has just emptied. Clearing it
    /// regardless lost that second move, and the data stayed in a folder no row named.
    async fn settled(&self, package_id: PackageId, reached: String) -> Result<Pass> {
        let settled = self
            .database
            .settle_package_move(package_id, reached)
            .await?;
        Ok(if settled { Pass::Over } else { Pass::Again })
    }

    /// Carries on every package move that is still recorded as outstanding, beside each other:
    /// those between the same drives wait for their turn, and one whose drive does not answer
    /// for nobody. Returns when all of them have ended.
    pub(crate) async fn relocate_outstanding(&self) {
        let packages = match self.database.packages_with_outstanding_move().await {
            Ok(packages) => packages,
            Err(error) => {
                tracing::warn!(%error, "outstanding category moves were not read");
                return;
            }
        };
        let mut moves = tokio::task::JoinSet::new();
        for package_id in packages {
            let scheduler = self.clone();
            moves.spawn(async move { scheduler.relocate_or_log(package_id).await });
        }
        while moves.join_next().await.is_some() {}
    }

    /// [`Self::relocate_package`] in a task of its own, for a loop that must not wait for it.
    pub(crate) fn relocate_in_background(&self, package_id: PackageId) {
        let scheduler = self.clone();
        tokio::spawn(async move { scheduler.relocate_or_log(package_id).await });
    }

    async fn relocate_or_log(&self, package_id: PackageId) {
        if let Err(error) = self.relocate_package(package_id).await {
            tracing::warn!(%package_id, %error, "an outstanding category move was not completed");
        }
    }

    /// Whether a move of `package_id` is recorded; one that cannot be read is asked for.
    async fn move_is_recorded(&self, package_id: PackageId) -> bool {
        self.database
            .package_previous_destination(package_id)
            .await
            .map_or(true, |former| former.is_some())
    }

    /// Runs the moves a package's post-processing held back, once its pipeline ended
    /// (RD-1290-01): the end is the package becoming completed or failed, whichever writes it.
    /// Cheap for every other package: one read finds nothing outstanding.
    ///
    /// `events` is subscribed by the caller, before the task runs, so no end falls between.
    pub(crate) async fn relocate_after_postprocess(
        self,
        mut events: tokio::sync::broadcast::Receiver<rd_core::EventEnvelope>,
    ) {
        loop {
            let event = tokio::select! {
                () = self.shutdown.cancelled() => return,
                event = events.recv() => event,
            };
            match event {
                Ok(event) => {
                    let Some(package_id) = postprocess_ended(&event) else {
                        continue;
                    };
                    // Asked here, in the order of the events; the move itself must not hold
                    // up the package that ends next.
                    if self.move_is_recorded(package_id).await {
                        self.relocate_in_background(package_id);
                    }
                }
                // The missed events may have held the end of a pipeline, so every outstanding
                // move is looked at instead; one still held back simply stays outstanding.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let scheduler = self.clone();
                    tokio::spawn(async move { scheduler.relocate_outstanding().await });
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            }
        }
    }
}

/// Whether the package's post-processing runs, or is due because its files just settled: then
/// its folder belongs to the pipeline, and a move would leave it a half-unpacked set.
fn awaits_postprocess(package: &rd_core::DownloadPackage, files: &[DownloadFile]) -> bool {
    match package.state {
        PackageState::Postprocessing => true,
        PackageState::Completed | PackageState::Failed => false,
        PackageState::Queued | PackageState::Downloading => {
            rd_core::ready_for_postprocess(package.kind, files)
        }
    }
}

/// The package a `package.state` event names when it announces an end: the package became
/// completed or failed, and was not so before.
fn postprocess_ended(event: &rd_core::EventEnvelope) -> Option<PackageId> {
    if event.kind != rd_core::EventKind::PackageState {
        return None;
    }
    let text = |key: &str| event.payload.get(key).and_then(serde_json::Value::as_str);
    let state = text("state")?;
    if !matches!(state, "completed" | "failed") || text("previous") == Some(state) {
        return None;
    }
    text("package_id")?.parse().ok()
}

/// Whether `from` holds this package's data alone, so its whole content may be carried over.
///
/// The two exceptions are the ones the sweep below also spares: the service download directory,
/// and the category directory itself (the shape of a row written before packages had their own
/// folder). Both are shared with other packages, whose files must never be dragged along; so is
/// a folder another package of the same name still names ([`SchedulerHandle::shares_directory`]).
fn owns_directory(from: &Path, to: &Path, downloads_directory: &Path) -> bool {
    from != downloads_directory && to.parent() != Some(from)
}

/// Removes what is left of a package's former directory once its data has moved on.
///
/// Both removals only take an empty directory, so anything the user kept there survives. Two
/// directories are deliberately spared: the service download directory, and the parent of the
/// new destination — that is the shape a row written before packages had their own folder has,
/// and it is the category directory itself, shared with every other package in it.
async fn sweep_former_directory(
    from: &Path,
    to: &Path,
    downloads_directory: &Path,
    import_id: Option<NzbImportId>,
) {
    if from == downloads_directory || to.parent() == Some(from) {
        return;
    }
    crate::finish::remove_if_empty(&staging_directory(from, import_id)).await;
    if import_id.is_some() {
        crate::finish::remove_if_empty(&staging_directory(from, None)).await;
    }
    crate::finish::remove_if_empty(from).await;
}

#[cfg(all(test, target_os = "linux"))]
#[path = "control_relocate_drives_tests.rs"]
mod drives_tests;
#[cfg(test)]
#[path = "control_relocate_leftovers_tests.rs"]
mod leftovers_tests;
#[cfg(test)]
#[path = "control_relocate_race_tests.rs"]
mod race_tests;
#[cfg(test)]
#[path = "control_relocate_same_folder_tests.rs"]
mod same_folder_tests;
#[cfg(test)]
#[path = "control_relocate_tests.rs"]
mod tests;
