//! What one file's part of a package move is: where its data may be, the verified move of its
//! payload, and its checkpoint.

use std::path::{Path, PathBuf};

use anyhow::Result;
use rd_core::{DownloadFile, NzbImportId, PackageId};
use rd_files::{
    PlacedCopy, VerifiedMoveError, identical_copy, place_verified, release_source,
    verified_move_file,
};

use super::place::discard_asides;
use crate::{
    SchedulerHandle,
    part_progress::{discard, discard_note, notes_of},
    promised::Own,
};

impl SchedulerHandle {
    /// The folders the package's data may be in besides `to`: the recorded former one first, then
    /// every folder an earlier, unfinished pass carried files to (RD-1580-20).
    ///
    /// One that is `to` by another path, a link or a second mount, is none: its files are where
    /// they belong, and moving them would take each for the copy of itself (RD-1640-10). Where that
    /// cannot be told the move fails, with every file in its place, and is tried again.
    pub(super) async fn move_origins(
        &self,
        package_id: PackageId,
        former: PathBuf,
        to: &Path,
    ) -> Result<Vec<PathBuf>> {
        let mut origins = vec![former];
        for target in self.database.package_move_targets(package_id).await? {
            let target = PathBuf::from(target);
            if !origins.contains(&target) {
                origins.push(target);
            }
        }
        let mut elsewhere = Vec::with_capacity(origins.len());
        for origin in origins {
            if origin != to && !self.drives.same_folder(&origin, to).await? {
                elsewhere.push(origin);
            }
        }
        Ok(elsewhere)
    }

    /// Moves one file's payload or its incomplete staging file from where it is among `origins`
    /// to `to`.
    ///
    /// Only the row's own payload moves (RD-1540-05): a row that never finished carries a name
    /// that may be a stranger's (the collision rule's skipped row names the file that was
    /// there before), and a name that is no plain name would reach outside its folder.
    ///
    /// The first origin that holds it has it: a pass removes a file from the older folder only
    /// once it is in the newer one, so what a later origin holds under the same name is the copy
    /// a stopped move left, which goes, or somebody else's file, which stays.
    pub(super) async fn relocate_file(
        &self,
        file: &DownloadFile,
        origins: &[PathBuf],
        to: &Path,
        import_id: Option<NzbImportId>,
    ) -> Result<()> {
        discard_asides(origins, to, file.id).await;
        let mut arrived: Option<PathBuf> = None;
        for from in origins {
            let own = self.payload(file, from).await?.and_then(|payload| {
                payload
                    .single(&file.file_name)
                    .map(|entry| from.join(entry))
            });
            let Some(payload) = own else { continue };
            if !tokio::fs::try_exists(&payload).await? {
                continue;
            }
            if let Some(target) = &arrived {
                release_copy(&payload, target).await?;
                continue;
            }
            tokio::fs::create_dir_all(to).await?;
            let target = self.move_payload(file, &payload, to).await?;
            if target.file_name() != payload.file_name()
                && let Some(name) = target.file_name().and_then(|value| value.to_str())
            {
                self.database
                    .set_download_file_name(file.id, name.to_owned())
                    .await?;
            }
            self.database
                .move_indexed_content(file.id, target.to_string_lossy().into_owned())
                .await?;
            arrived = Some(target);
        }
        // The checkpoint is carried over too, and not as an alternative to the payload: a job
        // that has both would otherwise leave its `.part` behind, which both loses the resume
        // point and keeps the old directory from ever being swept.
        carry_checkpoint(file, origins, to, import_id).await
    }

    /// Fetches the file's own `.part` out of a recorded move, for an attempt about to start
    /// (RD-1620-08): the row names the new folder already, and an attempt that found no `.part`
    /// there would begin at zero. Nothing to do, for one read, without an outstanding move.
    ///
    /// The attempt runs the file, so no move touches it meanwhile, and this one does not wait
    /// for the turn of the moves, which may be copying another package.
    pub(crate) async fn fetch_checkpoint(&self, file: &DownloadFile) -> Result<()> {
        let Some(former) = self
            .database
            .package_previous_destination(file.package_id)
            .await?
        else {
            return Ok(());
        };
        let Some(package) = self
            .database
            .get_package(file.package_id)
            .await?
            .filter(|package| !package.destination.is_empty())
        else {
            return Ok(());
        };
        let to = PathBuf::from(&package.destination);
        let origins = self
            .move_origins(file.package_id, PathBuf::from(former), &to)
            .await?;
        if origins.is_empty() || self.waits_for_drive_of(&origins, &to).await {
            return Ok(());
        }
        // On record as for a move: the attempt writes there from here on.
        self.database
            .record_package_move_target(file.package_id, package.destination.clone())
            .await?;
        carry_checkpoint(file, &origins, &to, package.nzb_import_id).await
    }

    /// Whether `from` holds this package's data alone, so its whole content may be carried over.
    ///
    /// Not while another package has files in it, by whichever path it names the folder
    /// (RD-1650-04), or is still to fetch some from it by a move of its own: two packages of one
    /// folder that got a new category together. What nobody's row names goes with the last of them.
    pub(super) async fn has_folder_alone(
        &self,
        package_id: PackageId,
        from: &Path,
    ) -> Result<bool> {
        let others = self
            .database
            .packages_with_files_in(package_id, from)
            .await?;
        Ok(others.is_empty())
    }

    /// Whether `from` is a folder made for packages. The service download directory and the
    /// category directory `to` lies in (the shape of a row written before packages had their own
    /// folder) are not: they hold every package's data, by whichever path they are named.
    ///
    /// # Errors
    ///
    /// When two of them cannot be compared: the move is tried again then.
    pub(super) async fn is_package_folder(&self, from: &Path, to: &Path) -> Result<bool> {
        if self
            .drives
            .same_folder(from, &self.config.downloads_directory)
            .await?
        {
            return Ok(false);
        }
        match to.parent() {
            Some(category) => Ok(!self.drives.same_folder(from, category).await?),
            None => Ok(true),
        }
    }

    /// Carries one finished payload into `to` with a verified move, recorded in the storage
    /// history (RD-150-02). Answers where it landed.
    ///
    /// The name it had is kept when that name is free in `to`, or when the file there is this
    /// very payload — what a move that stopped after its copy leaves behind. A file of the same
    /// name with other bytes belongs to somebody else and is never overwritten by a move; the
    /// payload is filed beside it instead.
    ///
    /// A failure that is in the history already is not written there again with every attempt.
    async fn move_payload(
        &self,
        file: &DownloadFile,
        payload: &Path,
        to: &Path,
    ) -> Result<PathBuf> {
        let entry = rd_db::NewStorageOperation {
            kind: rd_core::StorageOperationKind::Move,
            package_id: Some(file.package_id),
            download_id: Some(file.id),
            source_path: payload.to_string_lossy().into_owned(),
            target_path: to.join(&file.file_name).to_string_lossy().into_owned(),
            size_bytes: None,
        };
        let known = self.drives.failure_recorded(file.package_id, file.id);
        let mut operation = None;
        if !known {
            let started = self.database.start_storage_operation(entry.clone()).await?;
            operation = Some(started);
        }
        let result = self.place_payload(file, payload, to).await;
        let outcome = match &result {
            Ok((target, placed)) => rd_db::StorageOperationOutcome {
                target_path: Some(target.to_string_lossy().into_owned()),
                ..rd_db::StorageOperationOutcome::completed(
                    Some(placed.size_bytes),
                    placed.digest.clone(),
                )
            },
            Err(error) => rd_db::StorageOperationOutcome::failed(
                error
                    .downcast_ref::<VerifiedMoveError>()
                    .map_or("storage.move_failed", VerifiedMoveError::code),
                rd_core::error_with_causes(&**error),
            ),
        };
        if known && result.is_ok() {
            // The file has moved; an entry that cannot be written changes nothing about that.
            operation = self.database.start_storage_operation(entry).await.ok();
        }
        if let Some(operation) = operation
            && let Err(error) = self
                .database
                .finish_storage_operation(operation, outcome)
                .await
        {
            tracing::warn!(%error, download_id = %file.id, "the move was not recorded in the history");
        }
        if result.is_err() {
            self.drives.record_failure(file.package_id, file.id);
        }
        result.map(|(target, _)| target)
    }

    /// Brings the payload to `to` and removes the original.
    async fn place_payload(
        &self,
        file: &DownloadFile,
        payload: &Path,
        to: &Path,
    ) -> Result<(PathBuf, PlacedCopy)> {
        let own_copy = to.join(&file.file_name);
        // A file there that another download owns is that download's, however identical its
        // bytes: taking it for this move's own copy would leave two rows naming one file and
        // remove this payload. It is filed beside it instead, as before.
        // A name yt-dlp is on its way to is not taken either: it would write over the copy.
        let own = Own::File(file.id);
        let resumed = match identical_copy(payload, &own_copy).await? {
            Some(placed)
                if !self.promised_names(to, own).await?.holds(&file.file_name)
                    && !self.owned_by_another(&own_copy, Some(file.id)).await? =>
            {
                Some(placed)
            }
            _ => None,
        };
        let (target, placed) = match resumed {
            Some(placed) => (own_copy, placed),
            None => self.put_into(payload, to, &file.file_name, own).await?,
        };
        // The instant between a verified copy and the removal of the original: both are
        // there, identical. The next pass must finish the move with one copy, not file a
        // second one as `name (1)` and not lose either.
        rd_core::failpoint!("scheduler.before_move_source_removed", || {
            anyhow::anyhow!("crash point: scheduler.before_move_source_removed")
        });
        self.release_original(payload, to, &placed).await?;
        Ok((target, placed))
    }
}

/// Brings the file's `.part` from where it is among `origins` to `to`.
///
/// One that is in `to` already is the newer one: it gets its name there only once it is
/// complete, and every attempt since wrote to it. What an origin still holds is then the
/// original a stopped move did not remove, or was left behind by an attempt that could not
/// fetch it, and goes. Put over the newer one, it brought zeros back where the recorded
/// progress says the bytes are (RD-1620-08). Among the origins the last one is the newest.
///
/// One that is the `.part` in `to` itself, by another path, stays with its note (RD-1640-10).
async fn carry_checkpoint(
    file: &DownloadFile,
    origins: &[PathBuf],
    to: &Path,
    import_id: Option<NzbImportId>,
) -> Result<()> {
    let (staging, part_name) = match (import_id, file.nzb_file_id) {
        (Some(import_id), Some(nzb_file_id)) => (Some(import_id), format!("{nzb_file_id}.part")),
        _ => (None, format!("{}.part", file.id)),
    };
    let target_staging = staging_directory(to, staging);
    let target = target_staging.join(&part_name);
    for from in origins.iter().rev() {
        let source = staging_directory(from, staging).join(&part_name);
        if !tokio::fs::try_exists(&source).await? {
            continue;
        }
        if tokio::fs::try_exists(&target).await? {
            if rd_files::leads_to(&target, &source).await? {
                continue;
            }
            tokio::fs::remove_file(&source).await?;
            discard_note(&source).await;
            continue;
        }
        tokio::fs::create_dir_all(&target_staging).await?;
        // The notes first: a `.part` whose note stayed behind would count without it. One that is
        // there already, and not here any more, came with a pass that was stopped before the
        // `.part` followed.
        for (note, there) in notes_of(&source).iter().zip(notes_of(&target)) {
            if tokio::fs::try_exists(note).await? {
                discard(&there).await;
                verified_move_file(note, &there).await?;
            }
        }
        verified_move_file(&source, &target).await?;
    }
    Ok(())
}

/// Removes `copy` when it is the same file as the payload at `arrived`; other bytes under that
/// name are not this move's, and neither is the payload itself by another path.
async fn release_copy(copy: &Path, arrived: &Path) -> Result<()> {
    match place_verified(copy, arrived).await {
        Ok(placed) => Ok(release_source(copy, &placed).await?),
        Err(VerifiedMoveError::TargetTaken(_)) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// The staging directory a file of this kind writes its `.part` into, below `base`.
pub(crate) fn staging_directory(base: &Path, import_id: Option<NzbImportId>) -> PathBuf {
    match import_id {
        Some(import_id) => base.join(format!(".rdownloader-{import_id}")),
        None => base.join(".rdownloader"),
    }
}
