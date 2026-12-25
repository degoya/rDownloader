//! The half of a remote file transfer that has nothing to do with the protocol.
//!
//! FTP, SFTP and object storage differ only in how the bytes are asked for. Everything around that — the
//! `.rdownloader/<id>.part` staging file, the size-and-timestamp check that decides whether
//! a partial download may be continued, the throttled progress write, the guard on the
//! delivered length and the sync that has to precede the rename which publishes the file —
//! was a copy in each crate. Two corrections had to be made twice because of that, which is
//! the reason this shape now lives in one place and both runners drive it.
//!
//! The staging path itself and the length already on disk are *not* here: they are the one
//! part of this that the plugin transfer needs too, and that runner does not fit `Staging`, so
//! `rd_files::part_path` and `rd_files::existing_bytes` own them for all three callers.
//!
//! It is a crate of its own rather than part of `rd-files`, where shared file handling
//! otherwise belongs, because it needs `rd-db`, `rd-scheduler` and `rd-limits` and all three
//! depend on `rd-files` themselves — putting it there is a dependency cycle Cargo refuses.
//! Nor does it belong to either runner: `rd-sftp` depending on `rd-ftp` would compile, but it
//! says the wrong thing about what these two crates are to each other.

#![warn(unreachable_pub)]

mod remote;

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result};
use rd_core::{DownloadFile, Failure, FailureKind};
use rd_db::Database;
use rd_limits::ScopedLimiter;
use rd_scheduler::RunOutcome;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

pub use remote::{
    DirectoryLister, ListedEntry, LiveRemoteSettings, SharedRemoteSettings, credential_for, join,
    unless_stopped, walk,
};

/// How much is read from the remote source at a time.
const CHUNK_BYTES: usize = 64 * 1024;

/// How many bytes are written before the staging file is synced and the queue row updated.
///
/// The checkpoint that matters for a resume is the file on disk, so it is synced before the
/// row is told: the row never claims bytes the disk may not hold after a power cut (audit
/// 1.9.1, TR-17). The same rhythm as the HTTP engine's checkpoints, 8 MiB or two seconds,
/// so a fast line does not pay for a sync per megabyte and a slow one still shows progress.
const CHECKPOINT_BYTES: u64 = 8 * 1024 * 1024;

/// The longest the row waits for a checkpoint while bytes are arriving.
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(2);

/// What ended the read loop.
pub enum TransferEnd {
    /// The source closed after the payload.
    Complete,
    /// The queue asked the transfer to stop; the partial file is left in place.
    Stopped,
}

/// What the validators say about a partial file that is already on disk.
pub enum Resume {
    /// Nothing was downloaded yet; the validators for this attempt have been recorded.
    Fresh,
    /// The partial file is still valid and the transfer continues behind it.
    Continue,
    /// The partial file already holds the whole payload.
    Complete,
    /// The remote file moved under the partial download. The caller raises [`file_changed`]
    /// with its own code, because every stable code the queue reports names its protocol and
    /// the client translates that code rather than any text.
    Refused,
}

/// The failure for [`Resume::Refused`], under the caller's own stable `code`
/// (`ftp.file_changed`, `sftp.file_changed`).
#[must_use]
pub fn file_changed(code: &str) -> Failure {
    Failure::coded(
        FailureKind::Permanent,
        code,
        "The remote file changed since the partial download was written",
    )
}

/// The stable codes and wording one protocol puts on the shared failures.
///
/// Passed in as the caller's own constants for the same reason [`Resume::Refused`] carries
/// no failure: the code is part of each crate's published error vocabulary.
pub struct Labels {
    /// Stable code for a delivery whose length is not the size the server announced.
    pub length_mismatch: &'static str,
    /// Queue message for that mismatch.
    pub length_mismatch_message: &'static str,
    /// Message for a source that stops sending without ending the transfer.
    pub stalled: &'static str,
    /// `anyhow` context for opening the staging file.
    pub open_part: &'static str,
    /// `anyhow` context for the sync that has to precede the queue's publishing rename.
    pub flush_part: &'static str,
}

/// One remote file's staging area: the partial file, its validators and the sync that ends
/// it. The queue publishes it.
pub struct Staging<'a> {
    database: &'a Database,
    file: &'a DownloadFile,
    part_path: &'a Path,
    labels: Labels,
    committed: AtomicU64,
    /// Whether [`Self::committed`] is only what a broken connection left (RD-1650-18).
    kept: AtomicBool,
    size: u64,
}

impl<'a> Staging<'a> {
    /// Finds where the partial file may be continued and records the announced `size`.
    ///
    /// That is the smaller of the part file's length and the row's progress, and the part file
    /// is cut back to it (RD-1560-18). The row is written only after the bytes it names were
    /// synced, so it is the one checkpoint known to be on the disk; the length is not. After a
    /// power cut a file system may keep a length whose tail never reached the disk and reads
    /// back as zeros, and continuing behind that tail published a file with a hole in it that
    /// every length check passed.
    pub async fn open(
        database: &'a Database,
        file: &'a DownloadFile,
        part_path: &'a Path,
        size: u64,
        labels: Labels,
    ) -> Result<Self> {
        let on_disk = rd_files::existing_bytes(part_path).await;
        let checkpoint = database
            .get_download(file.id)
            .await?
            .map_or(0, |row| row.committed_bytes.get());
        let committed = on_disk.min(checkpoint);
        if on_disk > committed {
            tracing::info!(
                download = %file.id,
                on_disk,
                checkpoint = committed,
                "the partial file is longer than its last checkpoint; the rest is fetched again"
            );
            cut_back(part_path, committed)
                .await
                .context(labels.open_part)?;
        }
        // The other way round, a row ahead of a part file that lost its tail or is gone, would
        // claim bytes the disk does not hold; and a fresh start refuses a row with progress.
        if checkpoint > committed {
            database
                .set_download_progress(file.id, committed, None)
                .await?;
        }
        if committed == 0 {
            rd_files::discard_kept(part_path).await;
        }
        let kept = committed > 0
            && rd_files::kept_up_to(part_path, &file.id.to_string()).await >= committed;
        Ok(Self {
            database,
            file,
            part_path,
            labels,
            committed: AtomicU64::new(committed),
            kept: AtomicBool::new(kept),
            size,
        })
    }

    /// Bytes already on disk when this attempt started.
    #[must_use]
    pub fn committed(&self) -> u64 {
        self.committed.load(Ordering::Relaxed)
    }

    /// Whether those bytes are only what a broken connection left. Where they cannot be
    /// continued, the transfer starts over ([`Self::start_over`]) instead of failing.
    #[must_use]
    pub fn only_kept(&self) -> bool {
        self.kept.load(Ordering::Relaxed)
    }

    /// Gives up bytes that are [`Self::only_kept`]: the row, then the part file, which is cut to
    /// nothing, and records the validators for the fresh start. `false`, and nothing done, for
    /// progress of an ordinary checkpoint.
    pub async fn start_over(&self, etag: Option<String>, modified: Option<String>) -> Result<bool> {
        if !self.only_kept() {
            return Ok(false);
        }
        tracing::info!(
            download = %self.file.id,
            kept = self.committed(),
            "what a broken connection left cannot be continued; the transfer starts over"
        );
        self.database.reset_transfer(self.file.id).await?;
        cut_back(self.part_path, 0)
            .await
            .context(self.labels.open_part)?;
        rd_files::discard_kept(self.part_path).await;
        self.committed.store(0, Ordering::Relaxed);
        self.kept.store(false, Ordering::Relaxed);
        self.database
            .prepare_transfer(self.file.id, Some(self.size), etag, modified, Vec::new())
            .await?;
        Ok(true)
    }

    /// Decides whether the partial file may be continued, and records the validators when
    /// there is nothing to continue from.
    ///
    /// Size and modification time are all that either protocol offers to recognise the file
    /// again. When one of them moved, or a recorded time is no longer reported, the partial
    /// file is kept but the transfer is refused: continuing would write the new file's bytes
    /// behind the old file's, and nothing downstream would notice.
    pub async fn plan_resume(&self, modified: Option<String>) -> Result<Resume> {
        self.plan_resume_validated(None, modified).await
    }

    /// [`Self::plan_resume`] for a protocol that also names a version of the file: an object
    /// store's `ETag`. A different one refuses the resume exactly like a different size.
    ///
    /// The value is compared as an opaque string and nothing else. What an `ETag` is made of
    /// differs by service, upload path and encryption, so reading more into it — a digest of
    /// the content, say — would be a guess.
    pub async fn plan_resume_validated(
        &self,
        etag: Option<String>,
        modified: Option<String>,
    ) -> Result<Resume> {
        if self.committed() == 0 {
            self.database
                .prepare_transfer(self.file.id, Some(self.size), etag, modified, Vec::new())
                .await?;
            return Ok(Resume::Fresh);
        }
        let stored = self.database.load_transfer(self.file.id).await?;
        let size_changed = stored.total_bytes.is_some_and(|old| old != self.size);
        let time_changed = match (stored.last_modified.as_ref(), modified.as_ref()) {
            (Some(old), Some(new)) => old != new,
            // The bytes on disk were recorded with a timestamp the server no longer reports:
            // nothing confirms them any more, so size alone does not continue them (TR-03).
            (Some(_), None) => {
                tracing::warn!(
                    download = %self.file.id,
                    "the server no longer reports the modification time recorded for this \
                     partial file; the resume is refused"
                );
                true
            }
            (None, _) => false,
        };
        let version_changed = stored
            .etag
            .as_ref()
            .zip(etag.as_ref())
            .is_some_and(|(old, new)| old != new);
        // More on disk than the server says the whole file holds means the two disagree
        // about what was downloaded, whatever the validators claim.
        if size_changed || time_changed || version_changed || self.committed() > self.size {
            // What a broken connection left is not worth a refusal.
            return Ok(if self.start_over(etag, modified).await? {
                Resume::Fresh
            } else {
                Resume::Refused
            });
        }
        // Nor is it continued on the size alone (RD-1650-18): the date or the version has to be
        // the one it was fetched with, or a checksum has to be known, which the queue holds the
        // finished file against.
        let proven = self.file.expected_checksum.is_some()
            || (stored.last_modified.is_some() && modified.is_some())
            || (stored.etag.is_some() && etag.is_some());
        if !proven && self.start_over(etag, modified).await? {
            return Ok(Resume::Fresh);
        }
        if self.committed() == self.size {
            return Ok(Resume::Complete);
        }
        Ok(Resume::Continue)
    }

    /// Opens the staging file for appending, creating it on the first attempt.
    pub async fn open_part(&self) -> Result<tokio::fs::File> {
        let path = self.part_path.to_path_buf();
        let part = tokio::task::spawn_blocking(move || {
            let mut options = std::fs::OpenOptions::new();
            options.create(true).append(true);
            rd_files::open_in_staging(&path, || options.open(&path))
        })
        .await?
        .context(self.labels.open_part)?;
        Ok(tokio::fs::File::from_std(part))
    }

    /// Streams `source` into `sink` until it ends or the queue stops the transfer.
    ///
    /// The source must already be positioned at [`Self::committed`]; this function never
    /// seeks, because a protocol that silently ignored the request to resume would
    /// otherwise have its restart written on top of the existing partial file.
    ///
    /// A source that breaks or falls silent is an error, and what it sent until then is synced and
    /// recorded first, so the next attempt goes on from there (RD-1650-18). An error of the disk
    /// records nothing past the last checkpoint.
    pub async fn stream<R>(
        &self,
        source: &mut R,
        sink: &mut tokio::fs::File,
        bandwidth: &ScopedLimiter,
        cancellation: &CancellationToken,
        read_timeout: Duration,
    ) -> Result<TransferEnd>
    where
        R: AsyncRead + Unpin,
    {
        let mut buffer = vec![0u8; CHUNK_BYTES];
        let mut written = self.committed();
        let mut last_reported = self.committed();
        let mut reported_at = tokio::time::Instant::now();
        loop {
            // Also checked ahead of the select, which picks at random between two ready
            // branches: a transfer that has been stopped should not write another chunk.
            if cancellation.is_cancelled() {
                return Ok(TransferEnd::Stopped);
            }
            let read = tokio::select! {
                () = cancellation.cancelled() => return Ok(TransferEnd::Stopped),
                result = tokio::time::timeout(read_timeout, source.read(&mut buffer)) => match result {
                    Ok(result) => result.map_err(anyhow::Error::from),
                    Err(_) => Err(anyhow::anyhow!("{}", self.labels.stalled)),
                },
            };
            let read = match read {
                Ok(read) => read,
                Err(error) => {
                    self.keep(sink, written).await?;
                    return Err(error);
                }
            };
            if read == 0 {
                return Ok(TransferEnd::Complete);
            }
            // Throttle before writing, so the limit shapes what is pulled from the network
            // rather than only what reaches the disk.
            bandwidth.acquire(read).await?;
            sink.write_all(&buffer[..read]).await?;
            written += read as u64;
            if written.saturating_sub(last_reported) >= CHECKPOINT_BYTES
                || reported_at.elapsed() >= CHECKPOINT_INTERVAL
            {
                self.checkpoint(sink, written).await?;
                last_reported = written;
                reported_at = tokio::time::Instant::now();
            }
        }
    }

    /// How much of the file is in `sink` once its writes are through.
    pub async fn received(&self, sink: &mut tokio::fs::File) -> Result<u64> {
        sink.flush().await.context(self.labels.flush_part)?;
        Ok(rd_files::existing_bytes(self.part_path).await)
    }

    /// Records the first `written` bytes on the way out of a broken connection. While nothing but
    /// such bytes is on record, a note beside the part file says so first; without the note they
    /// are not recorded, and the next attempt starts where it would have without them.
    pub async fn keep(&self, sink: &mut tokio::fs::File, written: u64) -> Result<()> {
        let recorded = self
            .database
            .get_download(self.file.id)
            .await?
            .map_or(0, |row| row.committed_bytes.get());
        if written <= recorded {
            return Ok(());
        }
        let key = self.file.id.to_string();
        if (recorded == 0 || rd_files::kept_up_to(self.part_path, &key).await >= recorded)
            && let Err(error) = rd_files::note_kept(self.part_path, &key, written).await
        {
            tracing::warn!(download = %self.file.id, %error, "what arrived is not recorded");
            return Ok(());
        }
        self.checkpoint(sink, written).await
    }

    /// Makes the first `written` bytes durable, then records them.
    async fn checkpoint(&self, sink: &mut tokio::fs::File, written: u64) -> Result<()> {
        // The flush reports the last write's error, which the sync drops.
        sink.flush().await.context(self.labels.flush_part)?;
        sink.sync_data().await.context(self.labels.flush_part)?;
        // Durable on disk, not yet in the row: the next run resumes at the row's
        // checkpoint and fetches what lies behind it again (RD-1560-18).
        rd_core::failpoint!("transfer_file.before_progress_recorded", || {
            anyhow::anyhow!("crash point: transfer_file.before_progress_recorded")
        });
        self.database
            .set_download_progress(self.file.id, written, Some(self.size))
            .await
    }

    /// Syncs the staging file, then either reports the stop or checks the delivered length
    /// and hands the file over.
    pub async fn finish(&self, mut sink: tokio::fs::File, end: TransferEnd) -> Result<RunOutcome> {
        // The queue's rename publishes this file. Without the sync, a crash straight after it
        // leaves a file the queue calls Completed whose tail is still only in page cache.
        // The flush first: it reports the last write's error, which the sync drops.
        sink.flush().await.context(self.labels.flush_part)?;
        sink.sync_all().await.context(self.labels.flush_part)?;
        drop(sink);
        // Recorded on a stop too: the checkpoint cadence leaves the row up to 8 MiB behind the
        // part file, and a paused row showed that lag, and the traffic odometer undercounted
        // it, until the transfer was resumed (re-audit 1.9.1, RA-TR-05).
        let on_disk = rd_files::existing_bytes(self.part_path).await;
        self.database
            .set_download_progress(self.file.id, on_disk, Some(self.size))
            .await?;
        if matches!(end, TransferEnd::Stopped) {
            return Ok(RunOutcome::Stopped);
        }
        if on_disk != self.size {
            // Short *or* long, both mean the bytes on disk are not the file. Short is an
            // early end of the data connection; long is a server that acknowledged the
            // resume offset and then streamed from byte zero anyway, appending a second
            // copy behind the part already there.
            return Ok(RunOutcome::Failed(Failure::coded(
                FailureKind::Transient {
                    retry_after_seconds: None,
                },
                self.labels.length_mismatch,
                self.labels.length_mismatch_message,
            )));
        }
        Ok(self.hand_over())
    }

    /// Leaves the completed partial file to the queue, which decides the name by the collision
    /// rule and puts it in place (RD-1620-24).
    #[must_use]
    pub fn hand_over(&self) -> RunOutcome {
        RunOutcome::Fetched {
            part_path: self.part_path.to_path_buf(),
        }
    }
}

/// Truncates the part file to `length` and syncs that, so a second power cut cannot bring the
/// cut-off tail back.
async fn cut_back(part_path: &Path, length: u64) -> std::io::Result<()> {
    // Opened for writing: Windows changes and flushes a file's length only through a handle
    // with write access.
    let part = tokio::fs::OpenOptions::new()
        .write(true)
        .open(part_path)
        .await?;
    part.set_len(length).await?;
    part.sync_all().await
}

#[cfg(test)]
mod tests;
