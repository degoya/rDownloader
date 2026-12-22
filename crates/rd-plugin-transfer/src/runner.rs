//! One queue row, one plugin transfer attempt.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result};
use async_trait::async_trait;
use rd_core::{DownloadFile, DownloadKind, DownloadPackage, Failure, FailureKind};
use rd_files::{PartFile, StorageRoot};
use rd_plugin_host::{RemoteFile, TransferBackend, TransferOutcome, TransferTarget};
use rd_scheduler::{ExternalRunner, RunLimits, RunOutcome};
use tokio_util::sync::CancellationToken;

#[path = "runner_progress.rs"]
mod progress;
#[cfg(test)]
#[path = "runner_tests.rs"]
mod promotion_tests;
#[path = "runner_resume.rs"]
mod resume;

#[cfg(test)]
use progress::ProgressWrites;
use resume::discard_unowned_bytes;

/// Logs a write whose failure must not end the transfer but must not vanish either.
fn logged(result: Result<()>, what: &'static str) {
    if let Err(error) = result {
        tracing::warn!(error = %error, "could not {what}");
    }
}

/// Carries queue rows whose protocol comes from an installed backend.
pub struct PluginTransferRunner {
    backends: crate::TransferBackends,
    database: rd_db::Database,
    tls: Arc<rustls::ClientConfig>,
}

impl PluginTransferRunner {
    #[must_use]
    pub fn new(
        backends: crate::TransferBackends,
        database: rd_db::Database,
        custom_ca_pem: Vec<Vec<u8>>,
    ) -> Self {
        // A broken custom CA is refused rather than silently replaced by the platform roots;
        // if it cannot be built here the transfers fail at the handshake with a clear error
        // instead of trusting a different set of issuers.
        let tls = rd_http::tls_client_config(&custom_ca_pem)
            .or_else(|error| {
                tracing::warn!(error = %error, "custom CA unusable for plugin transfers");
                rd_http::tls_client_config(&[])
            })
            .map(Arc::new);
        Self {
            backends,
            database,
            tls: tls.unwrap_or_else(|_| {
                unreachable!("the platform trust store is required for any TLS at all")
            }),
        }
    }

    /// The backend this row must run on: the pinned one while a transfer has a pin, otherwise
    /// the newest that claims the scheme.
    ///
    /// A pin whose version is gone is refused while it holds a checkpoint or the staging file
    /// holds bytes, because only that build could continue them. A transfer stopped between
    /// its pin and its first byte has neither, so its pin is dropped and it begins anew on the
    /// newest backend (RD-1120-18).
    async fn backend_for(
        &self,
        file: &DownloadFile,
        scheme: &str,
        part_path: &Path,
    ) -> Result<std::result::Result<Chosen, Failure>> {
        let pinned = self
            .database
            .plugin_transfer(file.id)
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(error = %error, "could not read the plugin transfer checkpoint");
                None
            });
        if let Some(state) = pinned {
            if let Some(backend) = self
                .backends
                .pinned(&state.plugin_id, &state.plugin_version)
            {
                return Ok(Ok(Chosen {
                    backend: Arc::clone(backend),
                    checkpoint: state.checkpoint,
                    pinned: true,
                }));
            }
            if state.checkpoint.is_some() || rd_files::existing_bytes(part_path).await > 0 {
                // The half-written file belongs to a format only that build could read, so
                // continuing with another version would corrupt it silently.
                return Ok(Err(Failure::coded(
                    FailureKind::Unsupported,
                    "plugin.pinned_version_missing",
                    "The transfer backend version this download started on is not installed",
                )));
            }
            // Cleared rather than overwritten: saving a pin keeps the version a row has.
            self.database
                .clear_plugin_transfer(file.id)
                .await
                .context("drop the pin of a transfer that never wrote a byte")?;
        }
        let Some(backend) = self.backends.for_scheme(scheme) else {
            return Ok(Err(Failure::coded(
                FailureKind::Unsupported,
                "plugin.no_backend_for_scheme",
                "No installed plugin handles this link's protocol",
            )));
        };
        Ok(Ok(Chosen {
            backend: Arc::clone(backend),
            checkpoint: None,
            pinned: false,
        }))
    }

    /// Binds a transfer that has no pin yet to the backend version it is about to run on,
    /// after the probe and before the first byte (RD-1120-18), so a refused probe binds
    /// nothing. Not optional: a transfer that cannot record its pin does not start.
    async fn pin_before_first_byte(
        &self,
        file: &DownloadFile,
        (plugin_id, version): (&str, &str),
    ) -> Result<()> {
        self.database
            .save_plugin_transfer(file.id, plugin_id.to_owned(), version.to_owned(), None)
            .await
            .context("pin the plugin transfer to its backend version")?;
        // The pin is written, no byte is: the restart runs on the pinned version, or begins
        // anew when that version is gone (recovery matrix).
        rd_core::failpoint!("plugin_transfer.after_pin_saved", || {
            anyhow::anyhow!("crash point")
        });
        Ok(())
    }
}

/// The backend a row runs on, the checkpoint it resumes from and whether a pin binds it.
struct Chosen {
    backend: Arc<TransferBackend>,
    checkpoint: Option<Vec<u8>>,
    pinned: bool,
}

#[async_trait]
impl ExternalRunner for PluginTransferRunner {
    fn kind(&self) -> DownloadKind {
        DownloadKind::Plugin
    }

    /// The backend's checkpoint is resumed after the remote file was validated against it; the
    /// queue adopts, verifies and names the finished file (RD-1620-24).
    fn reuse(&self) -> rd_core::ReuseCapability {
        rd_core::ReuseCapability::STAGED_FOR_THE_QUEUE
    }

    fn leaves_in_staging(&self) -> bool {
        true
    }

    fn slot_capacity(&self) -> usize {
        // The strictest backend decides, because one semaphore covers the whole kind.
        self.backends.concurrency_floor().unwrap_or(1)
    }

    async fn run(
        &self,
        file: &DownloadFile,
        package: &DownloadPackage,
        cancellation: CancellationToken,
        limits: RunLimits,
    ) -> Result<RunOutcome> {
        let url = url::Url::parse(file.source.as_str())
            .with_context(|| format!("parse plugin transfer URL for {}", file.id))?;
        let part_path = staging_file(package, file).await?;
        let Chosen {
            backend,
            checkpoint,
            pinned,
        } = match self.backend_for(file, url.scheme(), &part_path).await? {
            Ok(found) => found,
            Err(failure) => return Ok(RunOutcome::Failed(failure)),
        };
        let manifest = backend.manifest();
        let plugin_id = manifest.id.to_string();
        let version = manifest.version.clone();
        if !pinned {
            discard_unowned_bytes(&part_path).await?;
        }

        let credential_ref = file.remote_credential_id.map(|id| id.to_string());
        let remote = match self
            .probe(
                &backend,
                file,
                &part_path,
                credential_ref.clone(),
                &cancellation,
                &limits,
            )
            .await?
        {
            Ok(remote) => remote,
            Err(failure) => return Ok(RunOutcome::Failed(failure)),
        };
        let committed = match self.resume_offset(file, &remote, &part_path).await {
            Ok(committed) => committed,
            Err(failure) => return Ok(RunOutcome::Failed(failure)),
        };
        if !pinned {
            self.pin_before_first_byte(file, (&plugin_id, &version))
                .await?;
        }

        // Fetched whole already: the file waited for an answer about its name, or a stop came
        // before the queue put it in place. The remote file is still the one it was taken from.
        if committed > 0 && remote.size == Some(committed) {
            return Ok(RunOutcome::Fetched { part_path });
        }

        // Not preallocated: the resume above reads how far the file got from its length, and a
        // file sized to the whole payload up front made a stopped transfer continue from its end,
        // with nothing but zeros behind the bytes that had arrived (RD-180-12).
        let part = PartFile::open(part_path.clone(), None).await?;
        let (state, progress_writes) = self.state(
            &backend,
            file.id,
            TransferTarget {
                // The guest gets a clone and the runner keeps the original, because whether the
                // file is complete is the host's decision, not the backend's. The clone shares
                // one file handle, so it has to be gone before the queue's rename: it lives only
                // in `state`, which is moved into `run` and dropped with the guest's store when
                // that call returns. `close` checks that rather than trusting it.
                part: part.clone(),
                committed,
                total: remote.size,
            },
            &cancellation,
            &limits,
        );
        let job = rd_plugin_host::TransferJob {
            url: file.source.to_string(),
            credential_ref,
            checkpoint,
        };
        let outcome = backend.run(state, job).await;
        // Before anything below writes the row, so no progress write lands after it.
        progress_writes.settle().await;
        self.conclude(outcome, file, part, &remote, (&plugin_id, &version))
            .await
    }
}

impl PluginTransferRunner {
    /// Asks the backend about the remote file before a byte is written.
    async fn probe(
        &self,
        backend: &TransferBackend,
        file: &DownloadFile,
        part_path: &Path,
        credential_ref: Option<String>,
        cancellation: &CancellationToken,
        limits: &RunLimits,
    ) -> Result<std::result::Result<RemoteFile, Failure>> {
        // The probe writes nothing, but it runs against a real store so a backend cannot
        // tell the two calls apart and keep state between them.
        let (probe_state, _) = self.state(
            backend,
            file.id,
            TransferTarget {
                part: PartFile::open(part_path.to_path_buf(), None).await?,
                committed: 0,
                total: None,
            },
            cancellation,
            limits,
        );
        Ok(backend
            .probe(probe_state, file.source.to_string(), credential_ref)
            .await)
    }

    /// Writes how the attempt ended: a stop keeps the checkpoint, a complete file is left to the
    /// queue, a failure keeps the pin to the backend build it started on.
    async fn conclude(
        &self,
        outcome: std::result::Result<TransferOutcome, Failure>,
        file: &DownloadFile,
        part: PartFile,
        remote: &RemoteFile,
        (plugin_id, version): (&str, &str),
    ) -> Result<RunOutcome> {
        match outcome {
            Ok(TransferOutcome::Stopped {
                committed,
                checkpoint,
            }) => {
                // A stop here leaves the bytes on disk without the checkpoint that pins them to
                // this backend version (RD-180-12, recovery matrix).
                rd_core::failpoint!("plugin_transfer.before_checkpoint_saved", || {
                    anyhow::anyhow!("crash point")
                });
                self.persist(file, plugin_id, version, Some(checkpoint))
                    .await;
                logged(
                    self.database
                        .set_download_progress(file.id, committed, remote.size)
                        .await,
                    "record a stopped plugin transfer's progress",
                );
                Ok(RunOutcome::Stopped)
            }
            Ok(TransferOutcome::Complete { committed, .. }) => {
                // The host decides what "complete" means. A backend reporting success on a
                // short file is a failed attempt, not a promoted stub; so is a file whose
                // length on disk is not the length the transfer accepted (RD-1560-03).
                let on_disk = rd_files::existing_bytes(part.path()).await;
                if let Some((failure, stray)) = unfinished(committed, on_disk, remote.size) {
                    if stray {
                        // Bytes past the end belong to no attempt; a retry starts clean.
                        let path = part.path().to_path_buf();
                        drop(part);
                        discard_unowned_bytes(&path).await?;
                    }
                    self.persist(file, plugin_id, version, None).await;
                    return Ok(RunOutcome::Failed(failure));
                }
                // Fails rather than handing over if the guest's clone somehow outlived `run`.
                // Promoting behind an open handle is a sharing violation on Windows and a
                // silent write into an already published file everywhere else.
                let part_path = part.close().await?;
                // The pin stays until the row is completed, which drops it: until then the
                // bytes are still this build's, and a next attempt recognises them as whole.
                self.persist(file, plugin_id, version, None).await;
                logged(
                    self.database
                        .set_download_progress(file.id, committed, remote.size)
                        .await,
                    "record a finished plugin transfer's progress",
                );
                Ok(RunOutcome::Fetched { part_path })
            }
            Err(failure) => {
                self.persist(file, plugin_id, version, None).await;
                Ok(RunOutcome::Failed(failure))
            }
        }
    }

    async fn persist(
        &self,
        file: &DownloadFile,
        plugin_id: &str,
        version: &str,
        checkpoint: Option<Vec<u8>>,
    ) {
        if let Err(error) = self
            .database
            .save_plugin_transfer(
                file.id,
                plugin_id.to_owned(),
                version.to_owned(),
                checkpoint,
            )
            .await
        {
            tracing::warn!(error = %error, "could not persist the plugin transfer checkpoint");
        }
    }
}

/// Why a file its backend calls complete is not promoted, and whether its staging bytes are
/// stray ones a retry must not continue from; `None` when the lengths agree (RD-1560-03).
///
/// The sink takes only contiguous writes inside the reported total, so on a real completion
/// what it accepted, the file's length and the probe's size are one number. A file shorter
/// than that is continued by the retry; one longer holds bytes no write of this attempt put
/// there, and is begun again.
fn unfinished(committed: u64, on_disk: u64, size: Option<u64>) -> Option<(Failure, bool)> {
    let expected = size.unwrap_or(committed);
    if committed == expected && on_disk == expected {
        return None;
    }
    let transient = FailureKind::Transient {
        retry_after_seconds: None,
    };
    if committed > expected || on_disk > expected {
        return Some((
            Failure::coded(
                transient,
                "plugin.transfer_length_mismatch",
                "The transferred file is longer than the transfer reported",
            ),
            true,
        ));
    }
    Some((
        Failure::coded(
            transient,
            "plugin.transfer_incomplete",
            "The transfer ended before the whole file arrived",
        ),
        false,
    ))
}

/// The staging file this row writes in its package's destination.
async fn staging_file(package: &DownloadPackage, file: &DownloadFile) -> Result<PathBuf> {
    let root = StorageRoot::download_destination(&package.destination).await?;
    rd_files::part_path(&root, file.id).await
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    use super::ProgressWrites;

    /// PLUG-19: a progress write still on its way when the attempt ends is waited for, so the
    /// outcome written after it is the last word in the row.
    #[tokio::test]
    async fn settling_waits_for_every_progress_write_started() {
        let writes = ProgressWrites::default();
        let landed = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&landed);
        writes.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            flag.store(true, Ordering::SeqCst);
        });

        writes.settle().await;

        assert!(landed.load(Ordering::SeqCst));
        assert!(writes.pending.lock().expect("lock").is_empty());
    }
}
