//! Deleting the volumes of an unpacked set: the files it was unpacked from, and nothing that has
//! taken their names since (RD-1650-06).

use std::path::{Path, PathBuf};

use anyhow::Result;
use rd_core::{PostprocessKind, PostprocessState, PostprocessStep};
use rd_files::{SeenFile, VerifiedMoveError};
use rd_postprocess::ArchiveSet;
use serde_json::{Value, json};

use super::{UnpackContext, place};
use crate::{
    Inner,
    plugin_step::relative_name,
    steps::{Outcome, checkpoint, checkpoint_coded, codes, path_string},
    sync_job::{self, Secured, Unsynced},
};

/// A set's volumes as they were before it was unpacked, or why they could not be looked at.
pub(super) type SeenVolumes = std::io::Result<Vec<SeenFile>>;

/// The volumes of `set` as they are now, taken before the set is unpacked.
pub(super) async fn seen(set: &ArchiveSet) -> SeenVolumes {
    let volumes = set.volumes.clone();
    tokio::task::spawn_blocking(move || volumes.iter().map(|path| SeenFile::now(path)).collect())
        .await
        .map_err(std::io::Error::other)?
}

/// Records that the volumes of the set unpacked from `source` stay, because what came out of them
/// could not be synced (RD-1650-25).
pub(super) async fn keep(inner: &Inner, owner: &str, source: &str, detail: String) -> Result<()> {
    checkpoint_coded(
        inner,
        owner,
        PostprocessKind::DeleteArchives,
        source,
        PostprocessState::Failed,
        None,
        crate::sync_job::kept(detail),
    )
    .await
}

/// The volumes of an unpacked set that are to go.
pub(super) struct Leaving {
    source: String,
    volumes: Vec<SeenFile>,
    /// The archive came out of another one, and goes at every level.
    nested: bool,
}

impl Leaving {
    /// Records that the volumes `seen` of `set` are to go, before the set is recorded as unpacked:
    /// a start after a stop finishes it (RD-1650-31). `None` when they could not be looked at
    /// before the unpack; they stay, and the step says why.
    pub(super) async fn record(
        inner: &Inner,
        context: &UnpackContext<'_>,
        set: &ArchiveSet,
        seen: SeenVolumes,
    ) -> Result<Option<Self>> {
        let source = path_string(set.first())?;
        let volumes = match seen {
            Ok(volumes) => volumes,
            Err(error) => {
                not_deleted(inner, context.owner, &source, error.to_string()).await?;
                return Ok(None);
            }
        };
        let leaving = Self {
            source,
            volumes,
            nested: context.nested,
        };
        leaving
            .set(
                inner,
                context.owner,
                context.directory,
                PostprocessState::Queued,
            )
            .await?;
        Ok(Some(leaving))
    }

    /// The step in `state`, with the volumes in its record.
    async fn set(
        &self,
        inner: &Inner,
        owner: &str,
        directory: &Path,
        state: PostprocessState,
    ) -> Result<()> {
        inner
            .database
            .checkpoint_postprocess_with(
                owner.to_owned(),
                PostprocessKind::DeleteArchives,
                self.source.clone(),
                state,
                None,
                None,
                Some(self.encode(directory)),
            )
            .await
    }

    /// `{"volumes": [[path below the package folder, size, time], …], "nested": bool}`.
    fn encode(&self, directory: &Path) -> Vec<u8> {
        let volume = |volume: &SeenFile| {
            let (path, size_bytes, nanos) = volume.to_record();
            let below = path.strip_prefix(directory).unwrap_or(path);
            json!([relative_name(below), size_bytes, nanos])
        };
        json!({
            "volumes": self.volumes.iter().map(volume).collect::<Vec<_>>(),
            "nested": self.nested,
        })
        .to_string()
        .into_bytes()
    }

    /// What an open `step` says is still to go; `None` for one without such a record.
    fn decode(step: &PostprocessStep, directory: &Path) -> Option<Self> {
        let open = matches!(
            step.state,
            PostprocessState::Queued | PostprocessState::Running
        );
        if step.kind != PostprocessKind::DeleteArchives || !open {
            return None;
        }
        let record: Value = serde_json::from_slice(step.checkpoint.as_deref()?).ok()?;
        let volume = |volume: &Value| {
            Some(SeenFile::from_record(
                directory.join(volume[0].as_str()?),
                volume[1].as_u64()?,
                volume[2].as_i64(),
            ))
        };
        let volumes = record["volumes"].as_array()?.iter().map(volume);
        Some(Self {
            source: step.source_path.clone(),
            volumes: volumes.collect::<Option<_>>()?,
            nested: record["nested"].as_bool()?,
        })
    }

    /// Removes the volumes and records the step. A volume that is not the one that was unpacked
    /// any more stays, and the step says so.
    pub(super) async fn delete(self, inner: &Inner, owner: &str, directory: &Path) -> Result<()> {
        crate::steps::stage(
            inner,
            owner,
            rd_core::PostprocessStage::DeletingArchives,
            None,
        )
        .await?;
        self.set(inner, owner, directory, PostprocessState::Running)
            .await?;
        let Self {
            source, volumes, ..
        } = self;
        let count = volumes.len();
        let removed = tokio::task::spawn_blocking(move || {
            volumes
                .iter()
                .try_for_each(|volume| volume.remove().map_err(|error| why_kept(&error)))
        })
        .await?;
        if let Err(detail) = removed {
            return not_deleted(inner, owner, &source, detail).await;
        }
        // A stop here, or a power cut, finds the archives gone and what came out of them on the
        // disk; the next start closes the step (recovery matrix).
        rd_core::failpoint!("postprocess.after_archives_deleted", || anyhow::anyhow!(
            "crash point"
        ));
        checkpoint_coded(
            inner,
            owner,
            PostprocessKind::DeleteArchives,
            &source,
            PostprocessState::Completed,
            None,
            Outcome::new(
                codes::ARCHIVES_REMOVED,
                &[("count", count.to_string())],
                format!("removed={count}"),
            ),
        )
        .await
    }

    fn paths(&self) -> Vec<PathBuf> {
        let path = |volume: &SeenFile| volume.to_record().0.to_path_buf();
        self.volumes.iter().map(path).collect()
    }
}

/// Finishes the deletions a stop left open, of sets that are recorded as unpacked: what came out of
/// them is synced again, and then the volumes go that are still the ones that were unpacked
/// (RD-1650-31). `deletes`: the package's archives are to go at all. Failures are noted in
/// `unsynced`; `false` when a stop came in between.
pub(crate) async fn finish_deletions(
    inner: &Inner,
    owner: &str,
    directory: &Path,
    deletes: bool,
    unsynced: &Unsynced,
) -> Result<bool> {
    let steps = inner.database.list_postprocess_steps(owner).await?;
    for step in &steps {
        let Some(leaving) = Leaving::decode(step, directory) else {
            continue;
        };
        // One that is not recorded as unpacked is unpacked again.
        let Some(unpacked) = steps
            .iter()
            .find(|other| place::is_unpacked(other) && other.source_path == step.source_path)
        else {
            continue;
        };
        let there = !sync_job::all_gone(directory, leaving.paths()).await?;
        if there && !deletes && !leaving.nested {
            let skipped = PostprocessState::Skipped;
            checkpoint(
                inner,
                owner,
                step.kind,
                &leaving.source,
                skipped,
                None,
                None,
            )
            .await?;
            continue;
        }
        if there {
            let (files, folders) = place::recorded(unpacked, directory);
            match sync_job::secure(inner, unsynced, directory, files, folders).await? {
                Secured::Done => {}
                Secured::Stopped => return Ok(false),
                Secured::Failed(detail) => {
                    keep(inner, owner, &leaving.source, detail).await?;
                    continue;
                }
            }
        }
        leaving.delete(inner, owner, directory).await?;
    }
    Ok(true)
}

/// Records that volumes stay, and why.
async fn not_deleted(inner: &Inner, owner: &str, source: &str, detail: String) -> Result<()> {
    checkpoint_coded(
        inner,
        owner,
        PostprocessKind::DeleteArchives,
        source,
        PostprocessState::Failed,
        None,
        Outcome::detailed(codes::DELETE_FAILED, detail),
    )
    .await
}

fn why_kept(error: &VerifiedMoveError) -> String {
    match error {
        VerifiedMoveError::Changed(path) => format!(
            "{}: not the file that was unpacked any more, so it stays",
            path.display()
        ),
        VerifiedMoveError::Io { from, source, .. } => format!("{}: {source}", from.display()),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use rd_core::{PackageId, PostprocessKind, PostprocessState, PostprocessStep};
    use rd_db::Database;
    use rd_postprocess::{ArchiveKind, ArchiveSet};

    use super::{Leaving, seen};

    async fn deleted(
        temp: &std::path::Path,
        change: impl FnOnce(&std::path::Path),
    ) -> (bool, PostprocessStep) {
        let database = Database::open(temp.join("extract.sqlite"))
            .await
            .expect("database");
        let volume = temp.join("a.zip");
        std::fs::write(&volume, b"archive").expect("volume");
        let set = ArchiveSet {
            kind: ArchiveKind::Zip,
            base: "a".to_owned(),
            volumes: vec![volume.clone()],
        };
        let owner = PackageId::new().to_string();
        let before = seen(&set).await;
        change(&volume);
        let leaving = Leaving {
            source: crate::steps::path_string(set.first()).expect("path"),
            volumes: before.expect("volumes"),
            nested: false,
        };
        leaving
            .delete(
                &crate::tests::extraction_inner(&database, temp),
                &owner,
                temp,
            )
            .await
            .expect("delete");
        let mut steps = database
            .list_postprocess_steps(&owner)
            .await
            .expect("steps");
        steps.retain(|step| step.kind == PostprocessKind::DeleteArchives);
        (volume.exists(), steps.remove(0))
    }

    #[tokio::test]
    async fn the_volumes_that_were_unpacked_go() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (there, step) = deleted(temp.path(), |_| {}).await;
        assert!(!there);
        assert_eq!(step.state, PostprocessState::Completed);
        assert_eq!(step.code.as_deref(), Some("postprocess.archives_removed"));
    }

    #[tokio::test]
    async fn a_file_that_took_the_name_of_a_volume_stays() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (there, step) = deleted(temp.path(), |volume| {
            std::fs::write(volume, b"something else").expect("another file");
        })
        .await;
        assert!(there);
        assert_eq!(step.state, PostprocessState::Failed);
        assert_eq!(step.code.as_deref(), Some("postprocess.delete_failed"));
    }
}
