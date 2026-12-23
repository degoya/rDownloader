//! What one file's part of a package move is: where its data may be, the verified move of its
//! payload, and its checkpoint.

use std::path::{Path, PathBuf};

use anyhow::Result;
use rd_core::{DownloadFile, DownloadId, NzbImportId, PackageId};
use rd_files::{VerifiedMoveError, place_verified, release_source, verified_move_file};

use crate::{
    SchedulerHandle,
    part_progress::{discard_note, note_of},
    promised::Own,
};

impl SchedulerHandle {
    /// The folders the package's data may be in besides `to`: the recorded former one first, then
    /// every folder an earlier, unfinished pass carried files to (RD-1580-20).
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
        origins.retain(|origin| origin != to);
        Ok(origins)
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

    /// Whether another package still names `directory` as its folder.
    pub(super) async fn shares_directory(
        &self,
        package_id: PackageId,
        directory: &str,
    ) -> Result<bool> {
        Ok(self
            .database
            .list_packages()
            .await?
            .iter()
            .any(|other| other.id != package_id && other.destination == directory))
    }

    /// Whether `path` is the payload another download's row names.
    async fn owned_by_another(&self, path: &Path, this: DownloadId) -> Result<bool> {
        let destinations = self
            .database
            .list_packages()
            .await?
            .into_iter()
            .map(|package| (package.id, PathBuf::from(package.destination)))
            .collect::<std::collections::HashMap<_, _>>();
        Ok(self
            .database
            .list_downloads()
            .await?
            .iter()
            .filter(|other| other.id != this && !other.file_name.is_empty())
            .filter_map(|other| {
                destinations
                    .get(&other.package_id)
                    .map(|destination| destination.join(&other.file_name))
            })
            .any(|payload| payload == path))
    }

    /// Carries one finished payload into `to` with a verified move, recorded in the storage
    /// history (RD-150-02). Answers where it landed.
    ///
    /// The name it had is kept when that name is free in `to`, or when the file there is this
    /// very payload — what a move that stopped after its copy leaves behind. A file of the same
    /// name with other bytes belongs to somebody else and is never overwritten by a move; the
    /// payload is filed beside it instead.
    async fn move_payload(
        &self,
        file: &DownloadFile,
        payload: &Path,
        to: &Path,
    ) -> Result<PathBuf> {
        // Like a file that finishes: from asking whether the name is free to taking it.
        let _turn = self.folder_turn(to).await;
        let promised = self.promised_names(to, Own::File(file.id)).await?;
        let mut target = to.join(&file.file_name);
        // A file there that another download owns is that download's, however identical its
        // bytes: taking it for this move's own copy would leave two rows naming one file and
        // remove this payload. It is filed beside it instead, as before.
        if promised.holds(&file.file_name) || self.owned_by_another(&target, file.id).await? {
            target = promised.free_path(to, &file.file_name);
        }
        let operation = self
            .database
            .start_storage_operation(rd_db::NewStorageOperation {
                kind: rd_core::StorageOperationKind::Move,
                package_id: Some(file.package_id),
                download_id: Some(file.id),
                source_path: payload.to_string_lossy().into_owned(),
                target_path: target.to_string_lossy().into_owned(),
                size_bytes: None,
            })
            .await?;
        let placed = match place_verified(payload, &target).await {
            Err(VerifiedMoveError::TargetTaken(_)) => {
                target = promised.free_path(to, &file.file_name);
                place_verified(payload, &target).await
            }
            other => other,
        };
        let result = async {
            let placed = placed?;
            // The instant between a verified copy and the removal of the original: both are
            // there, identical. The next pass must finish the move with one copy, not file a
            // second one as `name (1)` and not lose either.
            rd_core::failpoint!("scheduler.before_move_source_removed", || {
                VerifiedMoveError::Io {
                    from: payload.to_path_buf(),
                    to: target.clone(),
                    source: std::io::Error::other(
                        "crash point: scheduler.before_move_source_removed",
                    ),
                }
            });
            release_source(payload, &placed).await?;
            Ok::<_, VerifiedMoveError>(placed)
        }
        .await;
        let outcome = match &result {
            Ok(placed) => rd_db::StorageOperationOutcome {
                target_path: Some(target.to_string_lossy().into_owned()),
                ..rd_db::StorageOperationOutcome::completed(
                    Some(placed.size_bytes),
                    placed.digest.clone(),
                )
            },
            Err(error) => rd_db::StorageOperationOutcome::failed(
                error.code(),
                rd_core::error_with_causes(error),
            ),
        };
        if let Err(error) = self
            .database
            .finish_storage_operation(operation, outcome)
            .await
        {
            tracing::warn!(%error, download_id = %file.id, "the move was not recorded in the history");
        }
        result?;
        Ok(target)
    }
}

/// Brings the file's `.part` from where it is among `origins` to `to`.
///
/// One that is in `to` already is the newer one: it gets its name there only once it is
/// complete, and every attempt since wrote to it. What an origin still holds is then the
/// original a stopped move did not remove, or was left behind by an attempt that could not
/// fetch it, and goes. Put over the newer one, it brought zeros back where the recorded
/// progress says the bytes are (RD-1620-08). Among the origins the last one is the newest.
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
            tokio::fs::remove_file(&source).await?;
            discard_note(&source).await;
            continue;
        }
        tokio::fs::create_dir_all(&target_staging).await?;
        // The note first: a `.part` whose note stayed behind would count without it.
        discard_note(&target).await;
        let note = note_of(&source);
        if tokio::fs::try_exists(&note).await? {
            verified_move_file(&note, &note_of(&target)).await?;
        }
        verified_move_file(&source, &target).await?;
    }
    Ok(())
}

/// Removes `copy` when it is the same file as the payload at `arrived`; other bytes under that
/// name are not this move's.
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
