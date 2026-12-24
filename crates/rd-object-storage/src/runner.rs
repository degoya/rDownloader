//! Object storage as a scheduler runner: one object per queue entry.

use anyhow::Result;
use async_trait::async_trait;
use futures_util::TryStreamExt;
use object_store::{GetOptions, GetRange, path::Path};
use rd_core::{DownloadFile, DownloadKind, DownloadPackage, ObjectAddress, ObjectStorageProvider};
use rd_files::StorageRoot;
use rd_scheduler::{ExternalRunner, RunLimits, RunOutcome};
use rd_transfer_file::{Labels, Resume, Staging, unless_stopped};
use tokio_util::sync::CancellationToken;

use crate::{ObjectStorageService, error, head};

/// The stable code and the wording this crate puts on the shared transfer's failures.
const LABELS: Labels = Labels {
    length_mismatch: error::LENGTH_MISMATCH,
    length_mismatch_message: "The object download did not deliver the expected number of bytes",
    stalled: "the object storage service stopped sending data",
    open_part: "open the partial object download",
    flush_part: "flush the object download",
};

/// Downloads one object per queue row.
pub struct ObjectStorageRunner {
    service: ObjectStorageService,
}

impl ObjectStorageRunner {
    #[must_use]
    pub const fn new(service: ObjectStorageService) -> Self {
        Self { service }
    }
}

#[async_trait]
impl ExternalRunner for ObjectStorageRunner {
    fn kind(&self) -> DownloadKind {
        DownloadKind::ObjectStorage
    }

    /// The staged part file resumes once the object's validator (ETag, or Google's generation)
    /// still matches; the queue adopts, verifies and names the finished one. The ETag is no
    /// digest to verify it with.
    fn reuse(&self) -> rd_core::ReuseCapability {
        rd_core::ReuseCapability::STAGED_FOR_THE_QUEUE
    }

    fn leaves_in_staging(&self) -> bool {
        true
    }

    fn slot_capacity(&self) -> usize {
        self.service.max_parallel()
    }

    async fn run(
        &self,
        file: &DownloadFile,
        package: &DownloadPackage,
        cancellation: CancellationToken,
        limits: RunLimits,
    ) -> Result<RunOutcome> {
        let Some(address) = ObjectAddress::parse(&file.source).filter(|a| !a.is_prefix()) else {
            return Ok(RunOutcome::Failed(error::address_invalid()));
        };
        let Ok(location) = Path::parse(&address.key) else {
            return Ok(RunOutcome::Failed(error::address_invalid()));
        };
        let root = StorageRoot::download_destination(&package.destination).await?;
        let part_path = rd_files::part_path(&root, file.id).await?;

        // Chosen again at every start rather than pinned at enqueue, like an FTP login: a
        // profile that was fixed in the meantime is the one the retry should use.
        let profile = match self.service.resolve(&address).await? {
            Ok(profile) => profile,
            Err(failure) => return Ok(RunOutcome::Failed(failure)),
        };
        // Up to the first byte every step waits for a name server or the service alone. A stop ends
        // the wait, and the connection closes with the request that is dropped (RD-1650-18).
        let opening = self.service.open(&profile, &address.bucket);
        let Some(opened) = unless_stopped(&cancellation, opening).await else {
            return Ok(RunOutcome::Stopped);
        };
        let store = match opened? {
            Ok(store) => store,
            Err(failure) => return Ok(RunOutcome::Failed(failure)),
        };
        let Some(answer) = unless_stopped(&cancellation, head(&store, &location)).await else {
            return Ok(RunOutcome::Stopped);
        };
        let meta = match answer {
            Ok(meta) => meta,
            Err(error) => {
                return Ok(RunOutcome::Failed(error::classify(&error, &address.bucket)));
            }
        };

        let staging =
            Staging::open(self.service.database(), file, &part_path, meta.size, LABELS).await?;
        // The ETag is the object's version: compared as a string, never read as a digest.
        // Multipart and KMS-encrypted objects carry one that is not the content's MD5, and a
        // compatible service owes nothing either way.
        let modified = Some(crate::listing::instant(meta.last_modified).to_rfc3339());
        let resume = match staging
            .plan_resume_validated(validator(&meta), modified.clone())
            .await?
        {
            Resume::Refused => return Ok(RunOutcome::Failed(error::object_changed())),
            Resume::Complete => return Ok(staging.hand_over()),
            other => other,
        };
        let mut offset = if matches!(resume, Resume::Continue) {
            staging.committed()
        } else {
            0
        };
        // `If-Match` makes the service refuse the ranged read when the object was replaced
        // between the `HEAD` above and this request, which the staging cannot see. Google
        // also reads exactly the generation the `HEAD` saw; S3 and Azure are not asked for
        // their version id, which needs a permission (`s3:GetObjectVersion`) a plain read
        // key does not have, and the ETag already changes with every write.
        let options = |offset: u64| GetOptions {
            if_match: meta.e_tag.clone(),
            version: meta
                .version
                .clone()
                .filter(|_| profile.provider == ObjectStorageProvider::Gcs),
            range: (offset > 0).then_some(GetRange::Offset(offset)),
            ..GetOptions::default()
        };
        let asking = store.objects.get_opts(&location, options(offset));
        let Some(mut answer) = unless_stopped(&cancellation, asking).await else {
            return Ok(RunOutcome::Stopped);
        };
        // A service that does not serve the rest is asked for the whole object where only what a
        // broken connection left would be lost. That is given up once the object is on its way
        // (RD-1650-18).
        let not_continued = offset > 0
            && match &answer {
                Ok(body) => body.range.start != offset,
                Err(error) => {
                    error::classify(error, &address.bucket).code.as_deref()
                        == Some(error::REQUEST_FAILED)
                }
            };
        if not_continued && staging.only_kept() {
            let asking = store.objects.get_opts(&location, options(0));
            let Some(whole) = unless_stopped(&cancellation, asking).await else {
                return Ok(RunOutcome::Stopped);
            };
            if whole.is_ok() {
                staging.start_over(validator(&meta), modified).await?;
                offset = 0;
                answer = whole;
            }
        }
        let body = match answer {
            Ok(body) => body,
            Err(error) => {
                return Ok(RunOutcome::Failed(error::classify(&error, &address.bucket)));
            }
        };
        // A service that ignored the range would stream from byte zero onto the end of the
        // partial file; the staging's length check would catch it, but only after the whole
        // object went through a second time.
        if body.range.start != offset {
            return Ok(RunOutcome::Failed(error::object_changed()));
        }
        let mut reader =
            tokio_util::io::StreamReader::new(body.into_stream().map_err(std::io::Error::from));
        let mut sink = staging.open_part().await?;
        let end = staging
            .stream(
                &mut reader,
                &mut sink,
                &limits.bandwidth,
                &cancellation,
                self.service.timeout(),
            )
            .await?;
        staging.finish(sink, end).await
    }
}

/// What the staging compares to decide whether the partial file still belongs to the object:
/// the ETag, and the provider's version when it reports one — Google's generation, which
/// every overwrite changes, or the version id of a versioned S3 bucket or Azure container.
/// Google's metageneration is left out on purpose: it counts metadata edits, which leave the
/// bytes alone.
pub(crate) fn validator(meta: &object_store::ObjectMeta) -> Option<String> {
    match (&meta.e_tag, &meta.version) {
        (Some(etag), Some(version)) => Some(format!("{etag}; version={version}")),
        (Some(etag), None) => Some(etag.clone()),
        (None, Some(version)) => Some(format!("version={version}")),
        (None, None) => None,
    }
}
