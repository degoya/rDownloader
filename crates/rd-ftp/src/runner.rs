//! FTP/FTPS transport as a scheduler runner: one remote file per queue entry.

use anyhow::Result;
use async_trait::async_trait;
use rd_core::{DownloadFile, DownloadKind, DownloadPackage, Failure, FailureKind, RemoteTarget};
use rd_files::StorageRoot;
use rd_scheduler::{ExternalRunner, RunLimits, RunOutcome};
use rd_transfer_file::{Labels, Resume, Staging, TransferEnd, unless_stopped};
use tokio_util::sync::CancellationToken;

use crate::{
    FtpService,
    error::{self, classify},
};

/// The stable code and the wording this crate puts on the shared transfer's failures.
const LABELS: Labels = Labels {
    length_mismatch: error::CONNECT_FAILED,
    length_mismatch_message: "The FTP transfer did not deliver the expected number of bytes",
    stalled: "the FTP server stopped sending data",
    open_part: "open the partial FTP download",
    flush_part: "flush the FTP download",
};

/// Downloads one FTP file per queue row.
pub struct FtpRunner {
    service: FtpService,
}

impl FtpRunner {
    #[must_use]
    pub const fn new(service: FtpService) -> Self {
        Self { service }
    }
}

#[async_trait]
impl ExternalRunner for FtpRunner {
    fn kind(&self) -> DownloadKind {
        DownloadKind::Ftp
    }

    /// The staged part file resumes after its length and the server's validators were checked
    /// (`rd-transfer-file`); the queue adopts, verifies and names the finished one.
    fn reuse(&self) -> rd_core::ReuseCapability {
        rd_core::ReuseCapability::STAGED_FOR_THE_QUEUE
    }

    fn leaves_in_staging(&self) -> bool {
        true
    }

    fn slot_capacity(&self) -> usize {
        self.service.max_parallel()
    }

    /// FTP mirrors of a multi-source download: `REST` to a chunk's offset, `RETR`, read to its
    /// end (RD-150-03).
    fn range_source(&self) -> Option<std::sync::Arc<dyn rd_http::RangeSource>> {
        Some(std::sync::Arc::new(crate::mirror::FtpMirror::new(
            self.service.clone(),
        )))
    }

    async fn run(
        &self,
        file: &DownloadFile,
        package: &DownloadPackage,
        cancellation: CancellationToken,
        limits: RunLimits,
    ) -> Result<RunOutcome> {
        let Some(target) = RemoteTarget::parse(&file.source) else {
            return Ok(RunOutcome::Failed(Failure::coded(
                FailureKind::Permanent,
                error::CONNECT_FAILED,
                "The download address is not a valid FTP link",
            )));
        };
        let credential = match self
            .service
            .credential_for(file.remote_credential_id, &target)
            .await?
        {
            Ok(credential) => credential,
            Err(failure) => return Ok(RunOutcome::Failed(failure)),
        };

        let root = StorageRoot::download_destination(&package.destination).await?;
        let part_path = rd_files::part_path(&root, file.id).await?;

        let connecting = self
            .service
            .connect(&credential, limits.address_policy.as_ref());
        let Some(connected) = unless_stopped(&cancellation, connecting).await else {
            return Ok(RunOutcome::Stopped);
        };
        let mut connection = match connected? {
            Ok(connection) => connection,
            Err(error) => return Ok(RunOutcome::Failed(classify(&error))),
        };
        let outcome = self
            .execute(
                &mut connection,
                Transfer {
                    file,
                    target: &target,
                    part_path: &part_path,
                    cancellation,
                    bandwidth: &limits.bandwidth,
                },
            )
            .await;
        // The control connection is closed either way; a dropped socket leaves the server
        // holding a login slot until its own idle timeout expires.
        connection.quit().await;
        outcome
    }
}

/// Everything one transfer needs beyond the connection itself.
struct Transfer<'a> {
    file: &'a DownloadFile,
    target: &'a RemoteTarget,
    part_path: &'a std::path::Path,
    cancellation: CancellationToken,
    bandwidth: &'a rd_limits::ScopedLimiter,
}

impl FtpRunner {
    async fn execute(
        &self,
        connection: &mut crate::client::Connection,
        transfer: Transfer<'_>,
    ) -> Result<RunOutcome> {
        let Transfer {
            file,
            target,
            part_path,
            cancellation,
            bandwidth,
        } = transfer;
        let path = &target.path;
        // Between here and the first byte every step waits for the server alone, so a stop ends
        // the wait and leaves the connection where it is (RD-1620-13).
        macro_rules! step {
            ($step:expr) => {
                match unless_stopped(&cancellation, $step).await {
                    Some(result) => result,
                    None => {
                        connection.abandon();
                        return Ok(RunOutcome::Stopped);
                    }
                }
            };
        }
        let size = match step!(connection.size(path)) {
            Ok(size) => size as u64,
            Err(error) => return Ok(RunOutcome::Failed(classify(&error))),
        };
        // Without `MDTM` the size is the only validator left; a timestamp an earlier attempt
        // recorded then refuses the resume (TR-03), so the cause is worth a line in the log.
        let modified = match step!(connection.modified_at(path)) {
            Ok(modified) => modified.map(rd_core::Timestamp::to_rfc3339),
            // Not an answer without a time but no answer at all: another attempt asks again,
            // where a missing time would refuse the resume.
            Err(error @ suppaftp::FtpError::ConnectionError(_)) => {
                return Ok(RunOutcome::Failed(classify(&error)));
            }
            Err(error) => {
                tracing::warn!(
                    download = %file.id,
                    error = %rd_core::redact_text(&error.to_string()),
                    "the FTP server did not report the file's modification time"
                );
                None
            }
        };

        let staging = Staging::open(self.service.database(), file, part_path, size, LABELS).await?;
        match staging.plan_resume(modified.clone()).await? {
            // Size and timestamp are all FTP gives us to recognise the file again.
            Resume::Refused => {
                return Ok(RunOutcome::Failed(rd_transfer_file::file_changed(
                    error::FILE_CHANGED,
                )));
            }
            Resume::Complete => return Ok(staging.hand_over()),
            Resume::Continue => {
                if let Err(error) = step!(connection.resume_from(staging.committed() as usize)) {
                    let refused = matches!(error, suppaftp::FtpError::UnexpectedResponse(_));
                    // What a broken connection left starts over (RD-1650-18); a refused REST
                    // otherwise is not a transient server problem: it means this transfer can
                    // never be continued and needs a deliberate restart.
                    if !(refused && staging.start_over(None, modified.clone()).await?) {
                        return Ok(RunOutcome::Failed(if refused {
                            error::resume_unsupported()
                        } else {
                            classify(&error)
                        }));
                    }
                }
            }
            Resume::Fresh => {}
        }

        loop {
            let mut sink = staging.open_part().await?;
            let end = connection
                .retrieve(path, &staging, &mut sink, bandwidth, &cancellation)
                .await?;
            let not_continued = match &end {
                // The server said yes to REST and sent the file from its first byte.
                Ok(TransferEnd::Complete) => staging.received(&mut sink).await? > size,
                // It said no only now.
                Err(suppaftp::FtpError::UnexpectedResponse(_)) => {
                    staging.received(&mut sink).await? == staging.committed()
                }
                _ => false,
            };
            if not_continued && staging.only_kept() {
                drop(sink);
                staging.start_over(None, modified.clone()).await?;
                continue;
            }
            return match end {
                Ok(end) => staging.finish(sink, end).await,
                Err(error) => {
                    // The server reported the failure after the data connection had closed. What
                    // came through it is kept for the next attempt (RD-1650-18).
                    let received = staging.received(&mut sink).await?;
                    staging.keep(&mut sink, received).await?;
                    Ok(RunOutcome::Failed(classify(&error)))
                }
            };
        }
    }
}
