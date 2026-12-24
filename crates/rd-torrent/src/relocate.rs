//! Moving a torrent's files to another folder without adding it anew (RD-1100-10).
//!
//! librqbit 9.0.1 fixes a torrent's folder when the torrent is added and has no call that
//! changes it, live or paused. A move therefore takes the torrent out of the session with its
//! files kept, moves the files, points the package at the new folder and adds the torrent again
//! there; a seed hashes its data once at the new place and seeds on from it.
//!
//! The move is journalled in the row's torrent state ([`TorrentRelocation`]) before the first
//! file moves. Every file is placed verified ([`rd_files::place_verified`]): within one
//! filesystem a rename, across two a copy whose SHA-256 is compared before it takes its name,
//! with the original kept. The originals go only after the package names the new folder, so
//! that switch decides the outcome, and every state a stop can leave is one the next start
//! resolves from the package alone:
//!
//! | Stopped | The package names | The next start |
//! | --- | --- | --- |
//! | before or while the files are placed | the old folder | takes it back: renamed files return, copies and temporary copies go |
//! | after the switch, before the release | the new folder | finishes it: originals that are still what was copied go |
//!
//! A move that fails while it runs is taken back the same way at once, and the reason is kept on
//! the row ([`rd_core::TorrentJobState::relocation_error`]). One that could not be settled either is
//! settled by whoever adds the torrent next, before it does (RD-1660-06).
//!
//! A new folder inside the old one, or the other way round, is refused however the paths lead there
//! (RD-1660-02).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rd_core::{DownloadId, DownloadState, PackageId, TorrentRelocation};
use tokio::sync::OnceCell;

use crate::{TorrentError, TorrentErrorKind, TorrentService};

#[path = "relocate_files.rs"]
mod files;
#[path = "relocate_gates.rs"]
mod gates;

use gates::MoveHold;
pub(crate) use gates::{AddClaim, Gates};

use files::{
    Placed, are_nested, create_parent, discard, ensure_apart, exists, folder_is_free, place_all,
    release, remove_empty_folders, torrent_files,
};

/// A move that is journalled.
struct Relocation {
    id: DownloadId,
    package_id: PackageId,
    journal: TorrentRelocation,
    /// The torrent's files, relative to the package folder.
    files: Vec<PathBuf>,
}

impl Relocation {
    fn source_folder(&self) -> &Path {
        Path::new(&self.journal.from)
    }

    fn target_folder(&self) -> &Path {
        Path::new(&self.journal.to)
    }

    /// Whether the two folders lead into each other by now, asked once and kept in `answer`.
    async fn is_nested(&self, answer: &OnceCell<bool>) -> Result<bool> {
        answer
            .get_or_try_init(|| are_nested(self.source_folder(), self.target_folder(), &self.files))
            .await
            .copied()
    }
}

impl TorrentService {
    /// Bytes of one torrent's files that are on disk in its package folder: what a move to
    /// another filesystem has to copy.
    pub async fn relocation_bytes(&self, id: DownloadId) -> Result<u64> {
        let file = self
            .inner
            .database
            .get_download(id)
            .await?
            .context("download not found")?;
        let package = self
            .inner
            .database
            .get_package(file.package_id)
            .await?
            .context("package not found")?;
        let from = Path::new(&package.destination);
        let mut bytes = 0_u64;
        for relative in torrent_files(&self.job_state(id).await)? {
            if let Ok(metadata) = tokio::fs::metadata(from.join(relative)).await {
                bytes = bytes.saturating_add(metadata.len());
            }
        }
        Ok(bytes)
    }

    /// Journals the move of one torrent's files into the package folder `to`, takes the torrent
    /// out of the session and carries the move out in the background.
    ///
    /// Returns once the move is recorded; its outcome shows on the row — the package's new
    /// folder, or [`rd_core::TorrentJobState::relocation_error`] when it was taken back.
    ///
    /// # Errors
    ///
    /// With a [`TorrentErrorKind`] while the torrent is being moved or added, when it neither seeds
    /// nor is paused, and when one of the two folders lies inside the other.
    pub async fn start_relocation(&self, id: DownloadId, to: PathBuf) -> Result<()> {
        let service = self.clone();
        let (begun, answer) = tokio::sync::oneshot::channel();
        // In a task from the first step on: a client that goes away drops its handler, and must not
        // take a move with it that has the torrent out of the session (RD-1660-06).
        tokio::spawn(async move {
            let relocation = match service.begin_relocation(id, to).await {
                Ok(relocation) => relocation,
                Err(error) => {
                    let _ = begun.send(Err(error));
                    return;
                }
            };
            // Nobody listens any more when the client has gone; the move goes on.
            let _ = begun.send(Ok(()));
            if let Err(error) = service.carry_out(relocation).await {
                tracing::warn!(download_id = %id, %error, "torrent move did not complete");
            }
        });
        answer.await.context("the move ended before it began")?
    }

    /// [`Self::start_relocation`] start to finish, for the tests.
    #[cfg(test)]
    pub(crate) async fn relocate(&self, id: DownloadId, to: PathBuf) -> Result<()> {
        let relocation = self.begin_relocation(id, to).await?;
        self.carry_out(relocation).await
    }

    /// Whether a move of this torrent's files runs in this process right now.
    pub async fn is_relocating(&self, id: DownloadId) -> bool {
        self.inner.gates.is_relocating(id)
    }

    /// Holds off any move of this torrent until the returned claim is dropped, or `None` while
    /// a move runs. Whoever adds the torrent holds it from its check until the torrent is in the
    /// session, and reads the package's folder under it.
    pub(crate) fn begin_add(&self, id: DownloadId) -> Option<AddClaim<'_>> {
        self.inner.gates.begin_add(id)
    }

    /// Looks after the gate this torrent's move holds.
    fn hold(&self, id: DownloadId) -> MoveHold<'_> {
        MoveHold::of(&self.inner.gates, &self.inner.dropped_seeds, id)
    }

    async fn begin_relocation(&self, id: DownloadId, to: PathBuf) -> Result<Relocation> {
        self.inner.gates.begin_relocation(id)?;
        let hold = self.hold(id);
        let begun = match self.settle_journal(id).await {
            Ok(()) => self.journal_relocation(id, to).await,
            Err(error) => {
                hold.end();
                return Err(error.context("settle the torrent's former move"));
            }
        };
        if begun.is_err() {
            // Nothing moved; a seed that already left the session takes it up again, before
            // another move can begin.
            self.resume_if_seeding(id).await;
            hold.end();
        } else {
            hold.hand_on();
        }
        begun
    }

    async fn journal_relocation(&self, id: DownloadId, to: PathBuf) -> Result<Relocation> {
        let file = self
            .inner
            .database
            .get_download(id)
            .await?
            .context("download not found")?;
        // Looked at under the gate: a run that began since the caller looked has the torrent.
        if !matches!(file.state, DownloadState::Seeding | DownloadState::Paused) {
            return Err(TorrentError::new(
                TorrentErrorKind::NotMovable,
                "only a seeding or paused torrent can be moved",
            )
            .into());
        }
        let package = self
            .inner
            .database
            .get_package(file.package_id)
            .await?
            .context("package not found")?;
        let files = torrent_files(&self.job_state(id).await)?;
        // Whatever is in the new folder would be mistaken for the torrent's when a move is
        // taken back; the REST layer refuses such a target before it gets here.
        anyhow::ensure!(folder_is_free(&to).await, "the target folder is not empty");
        ensure_apart(Path::new(&package.destination), &to, &files).await?;
        // Out of the session with its files kept, and out of the registry with it, so neither
        // the supervisor nor the statistics reach for a torrent that is not there. First, so
        // that no seeding pass writes the torrent state over the journal below.
        self.forget(id).await;
        if file.state == DownloadState::Seeding {
            // The torrent does not seed while its files move.
            self.close_seed_clock(id).await;
        }
        let relocation = Relocation {
            id,
            package_id: package.id,
            journal: TorrentRelocation {
                from: package.destination.clone(),
                to: to.to_string_lossy().into_owned(),
                started_at: rd_core::Timestamp::now(),
            },
            files,
        };
        // Durable before anything moves: it is what tells the next start a move was under way.
        self.write_journal(&relocation, true).await?;
        Ok(relocation)
    }

    /// Writes the journal into the row's torrent state; `fresh` also clears the reason the
    /// previous move was taken back.
    ///
    /// The state is one blob that every torrent control writes as a whole, so a write that read
    /// it before the journal was there can drop it again. The journal is therefore written once
    /// more right before the commit, the step after which losing it would matter.
    async fn write_journal(&self, relocation: &Relocation, fresh: bool) -> Result<()> {
        let journal = relocation.journal.clone();
        self.edit_job_state(relocation.id, move |state| {
            if !fresh && state.relocation.as_ref() == Some(&journal) {
                return None;
            }
            state.relocation = Some(journal);
            if fresh {
                state.relocation_error = None;
            }
            Some(())
        })
        .await
        .context("record the move")?;
        Ok(())
    }

    async fn carry_out(&self, relocation: Relocation) -> Result<()> {
        let hold = self.hold(relocation.id);
        let result = self.run_relocation(&relocation).await;
        hold.end();
        // Not settled either: the files may be in either folder, so the seed was not added. The
        // supervisor tries again at its next pass, once the gate is open.
        if result.is_err() && self.job_state(relocation.id).await.relocation.is_some() {
            self.inner.dropped_seeds.wait(relocation.id);
        }
        result
    }

    async fn run_relocation(&self, relocation: &Relocation) -> Result<()> {
        let committed = match place_all(relocation).await {
            Ok(placed) => {
                rd_core::failpoint!("torrent.before_relocation_commit", || anyhow::anyhow!(
                    "crash point: torrent.before_relocation_commit"
                ));
                match self.write_journal(relocation, false).await {
                    Ok(()) => self.commit(relocation).await.map(|()| placed),
                    Err(error) => Err(error),
                }
            }
            Err(error) => Err(error),
        };
        let placed = match committed {
            Ok(placed) => placed,
            Err(error) => {
                if let Err(settling) = self.settle(relocation, &format!("{error:#}")).await {
                    // The journal stays, for whoever adds the torrent next.
                    tracing::warn!(download_id = %relocation.id, error = %settling, "torrent move could not be settled yet");
                    return Err(error);
                }
                self.resume_if_seeding(relocation.id).await;
                return Err(error);
            }
        };
        rd_core::failpoint!("torrent.after_relocation_commit", || anyhow::anyhow!(
            "crash point: torrent.after_relocation_commit"
        ));
        self.finish(relocation, &placed).await?;
        self.resume_if_seeding(relocation.id).await;
        tracing::info!(download_id = %relocation.id, to = %relocation.journal.to, "torrent moved");
        Ok(())
    }

    /// Points the package at the new folder: the step after which the move counts as done.
    async fn commit(&self, relocation: &Relocation) -> Result<()> {
        let switched = self
            .inner
            .database
            .switch_package_destination(
                relocation.package_id,
                relocation.journal.from.clone(),
                relocation.journal.to.clone(),
            )
            .await?;
        anyhow::ensure!(
            switched,
            "the package no longer names the folder the move started from"
        );
        Ok(())
    }

    /// Ends a move that did not run to its end the way the package says it went: finished when
    /// it already names the new folder, taken back with `reason` otherwise.
    ///
    /// Read from the package rather than from the error at hand, because a commit whose answer
    /// was lost may still have been written.
    async fn settle(&self, relocation: &Relocation, reason: &str) -> Result<()> {
        let committed = self
            .inner
            .database
            .get_package(relocation.package_id)
            .await?
            .is_some_and(|package| package.destination == relocation.journal.to);
        if committed {
            self.finish(relocation, &Placed::new()).await
        } else {
            self.take_back(relocation, reason).await
        }
    }

    /// Ends the move with every file at the new place exactly once; `placed` is what this process
    /// put there.
    async fn finish(&self, relocation: &Relocation, placed: &Placed) -> Result<()> {
        let nested = OnceCell::new();
        for relative in &relocation.files {
            let source = relocation.source_folder().join(relative);
            let target = relocation.target_folder().join(relative);
            if exists(&source).await? {
                // Every file is at the new place since the commit. This may be one of them.
                if relocation.is_nested(&nested).await? {
                    tracing::warn!(path = %source.display(), "a file was left in the former folder of a torrent, which leads into the new one");
                } else {
                    release(&source, &target, placed.get(relative)).await?;
                }
            }
            discard(&rd_files::move_temporary_of(&target)).await?;
        }
        remove_empty_folders(relocation.source_folder(), &relocation.files).await;
        self.update_job_state(relocation.id, |state| {
            state.relocation = None;
            state.relocation_error = None;
        })
        .await?;
        // A session entry restored from a list written before the move would seed from the
        // old folder; the next add starts from the package's.
        self.forget(relocation.id).await;
        Ok(())
    }

    /// Ends the move with every file at the old place exactly once and the reason kept.
    async fn take_back(&self, relocation: &Relocation, reason: &str) -> Result<()> {
        let nested = OnceCell::new();
        for relative in &relocation.files {
            let source = relocation.source_folder().join(relative);
            let target = relocation.target_folder().join(relative);
            discard(&rd_files::move_temporary_of(&target)).await?;
            if !exists(&target).await? {
                continue;
            }
            if exists(&source).await? {
                // The file itself by another path is no copy of it (RD-1640-10).
                if rd_files::leads_to(&source, &target).await?
                    || relocation.is_nested(&nested).await?
                {
                    continue;
                }
                // A copy beside the original that stayed: the original is the file. Only a
                // true copy goes; anything else under that name is left as it is.
                if rd_files::same_content(&source, &target, None).await? {
                    discard(&target).await?;
                } else {
                    tracing::warn!(path = %target.display(), "a file that is not the torrent's copy was left in the move's target folder");
                }
            } else {
                // Renamed: it goes back the way it came.
                create_parent(&source).await?;
                rd_files::move_file(&target, &source).await?;
            }
        }
        remove_empty_folders(relocation.target_folder(), &relocation.files).await;
        let reason_kept = reason.to_owned();
        self.update_job_state(relocation.id, move |state| {
            state.relocation = None;
            state.relocation_error = Some(reason_kept);
        })
        .await?;
        tracing::warn!(download_id = %relocation.id, reason, "torrent move taken back");
        Ok(())
    }

    /// Finishes or takes back every move a stop interrupted, before the seeds are taken up
    /// again: finished when the package already names the new folder, taken back otherwise.
    pub(crate) async fn resolve_relocations(&self) -> Result<()> {
        for (id, state) in self.inner.database.all_download_torrent_states().await? {
            if state.relocation.is_some()
                && let Err(error) = self.settle_left_move(id).await
            {
                tracing::warn!(download_id = %id, %error, "interrupted torrent move could not be resolved");
            }
        }
        Ok(())
    }

    /// Settles a move of this torrent that stopped half way, before the torrent is added: its files
    /// may be in either folder. Nothing when there is none, or while a move runs.
    pub(crate) async fn settle_left_move(&self, id: DownloadId) -> Result<()> {
        if self.job_state(id).await.relocation.is_none()
            || self.inner.gates.begin_relocation(id).is_err()
        {
            return Ok(());
        }
        let hold = self.hold(id);
        let settled = self.settle_journal(id).await;
        hold.end();
        settled
    }

    /// [`Self::settle_left_move`] for a caller that holds the gate of a move.
    async fn settle_journal(&self, id: DownloadId) -> Result<()> {
        let state = self.job_state(id).await;
        let Some(journal) = state.relocation.clone() else {
            return Ok(());
        };
        let Some(file) = self.inner.database.get_download(id).await? else {
            return Ok(());
        };
        let relocation = Relocation {
            id,
            package_id: file.package_id,
            journal,
            files: torrent_files(&state)?,
        };
        self.settle(&relocation, "the move was interrupted by a stop")
            .await
    }

    /// Adds a seeding row's torrent again from the folder its package names.
    async fn resume_if_seeding(&self, id: DownloadId) {
        let Ok(Some(file)) = self.inner.database.get_download(id).await else {
            return;
        };
        if file.state != DownloadState::Seeding {
            return;
        }
        let Ok(Some(package)) = self.inner.database.get_package(file.package_id).await else {
            return;
        };
        match crate::seeding::resume(self, &file, &package).await {
            // A recheck the move cut short is this check.
            Ok(()) => self.report_recheck(id),
            Err(error) => {
                tracing::warn!(download_id = %id, %error, "seed could not be taken up again after its move");
            }
        }
    }
}

#[cfg(test)]
#[path = "relocate_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "relocate_order_tests.rs"]
mod order_tests;

#[cfg(all(test, unix))]
#[path = "relocate_nested_tests.rs"]
mod nested_tests;

#[cfg(all(test, feature = "failpoints"))]
#[path = "relocate_crash_tests.rs"]
mod crash_tests;
