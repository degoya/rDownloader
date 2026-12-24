//! Uploading a finished package to object storage (RD-150-04).
//!
//! The third way out of the pipeline, beside [`crate::rclone_job`] and
//! [`crate::storage_upload`], picked by an `object-storage:<profile>/<bucket>/<prefix>` remote.
//! It keeps the plugin path's rule — **commit before delete**: a local file goes only after
//! the service confirmed, separately from the upload, that it holds all of it. What it adds is
//! that an interrupted upload is continued part by part after a restart instead of started
//! over, which is what `crates/rd-object-storage` records the parts for.

use std::{path::Path, sync::OnceLock};

use anyhow::Result;
use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::{
    storage_upload::{UploadProgress, UploadReport},
    upload_folder::{self, Reserved},
};

/// One package on its way to one bucket.
pub struct ObjectUpload<'a> {
    /// The post-processing owner (the package id); the upload records are kept under it.
    pub owner: &'a str,
    /// The package's own folder below the destination ([`crate::upload_folder`]), as it is.
    pub folder: &'a str,
    pub directory: &'a Path,
    /// File paths relative to the package directory, `/` between folders (`Film/film.mkv`);
    /// the relative path is kept in the object key.
    pub files: &'a [String],
    /// `<bucket>/<prefix>` as configured; the bucket may be left out for a profile bound to one.
    pub destination: &'a str,
    pub progress: UploadProgress,
    /// Stopping between parts leaves the upload where it is for the next run.
    pub stop: CancellationToken,
    /// The upload limit the parts are paced by (RD-150-15).
    pub bandwidth: rd_limits::ScopedLimiter,
}

/// The configured object storage profiles, as this crate needs to see them.
#[async_trait]
pub trait ObjectUploader: Send + Sync {
    /// Names a destination so that two are told apart and one is known again, whichever profile
    /// leads to it, without a secret; or says why nothing can be uploaded there.
    async fn place(
        &self,
        profile_id: &str,
        destination: &str,
    ) -> Result<Result<String, UploadReport>>;

    /// The names of the folders directly below a destination, or in words why nobody can tell.
    async fn folders(
        &self,
        profile_id: &str,
        destination: &str,
    ) -> Result<Result<Vec<String>, String>>;

    /// Uploads one package into the bucket of `profile_id` and verifies what arrived.
    async fn upload(&self, profile_id: &str, upload: ObjectUpload<'_>) -> Result<UploadReport>;
}

/// The profile and destination named by an `object-storage:<profile>/<destination>` remote.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ObjectRemote<'a> {
    pub profile_id: &'a str,
    pub destination: &'a str,
}

/// Reads a configured remote as an object storage target, or `None` for any other kind.
pub(crate) fn parse_object_remote(remote: &str) -> Option<ObjectRemote<'_>> {
    let rest = remote.strip_prefix("object-storage:")?;
    let (profile_id, destination) = rest.split_once('/').unwrap_or((rest, ""));
    let profile_id = profile_id.trim();
    (!profile_id.is_empty()).then_some(ObjectRemote {
        profile_id,
        destination: destination.trim(),
    })
}

/// Runs the upload step into object storage and says how it ended, as the other two upload
/// paths do; `configured` is the remote the step was planned under.
// The same inputs the plugin upload path takes plus the name the package's folder begins with; a
// struct would exist only for this one call.
#[expect(clippy::too_many_arguments)]
pub(crate) async fn run(
    inner: &crate::Inner,
    owner: &str,
    configured: &str,
    remote: ObjectRemote<'_>,
    package_name: &str,
    directory: &Path,
    files: &[String],
    mode: crate::rclone_job::UploadMode,
) -> Result<crate::steps::StepEnd> {
    // Where the package went, for the step.
    let output = OnceLock::new();
    let sent_to = &output;
    let upload = inner.objects.as_ref().map(|uploader| {
        move |progress: UploadProgress| async move {
            let RemoteFolder { folder, shown } =
                match remote_folder(inner, owner, uploader.as_ref(), remote, package_name).await? {
                    Ok(found) => found,
                    Err(report) => return Ok(report),
                };
            let _ = sent_to.set(shown);
            uploader
                .upload(
                    remote.profile_id,
                    ObjectUpload {
                        owner,
                        folder: &folder,
                        directory,
                        files,
                        destination: remote.destination,
                        progress,
                        stop: inner.shutdown.child_token(),
                        bandwidth: inner.upload_limit(),
                    },
                )
                .await
        }
    });
    crate::upload_step::run(
        inner,
        crate::upload_step::UploadStep {
            owner,
            label: configured,
            // The bucket path, not the profile id in front of it; a bucket-bound profile has
            // none, and the package's own folder is what it uploads into.
            shown: if remote.destination.is_empty() {
                package_name
            } else {
                remote.destination
            },
            directory,
            output: &output,
            mode,
            unavailable: "object storage uploads are not available",
        },
        upload,
    )
    .await
}

/// The package's folder in the bucket.
struct RemoteFolder {
    folder: String,
    /// The bucket path with it.
    shown: String,
}

/// Finds it, or says how the upload ends without one.
async fn remote_folder(
    inner: &crate::Inner,
    owner: &str,
    uploader: &dyn ObjectUploader,
    remote: ObjectRemote<'_>,
    package_name: &str,
) -> Result<Result<RemoteFolder, UploadReport>> {
    let ObjectRemote {
        profile_id,
        destination,
    } = remote;
    let place = match uploader.place(profile_id, destination).await? {
        Ok(place) => place,
        Err(report) => return Ok(Err(report)),
    };
    let list = async {
        match uploader.folders(profile_id, destination).await {
            Ok(listed) => listed,
            Err(error) => Err(format!("{error:#}")),
        }
    };
    let folder = match upload_folder::reserve(inner, owner, &place, package_name, list).await? {
        Reserved::Folder(folder) => folder,
        Reserved::Stopped => return Ok(Err(UploadReport::Stopped)),
        Reserved::Unknown(detail) => {
            let outcome = upload_folder::unknown(&detail);
            return Ok(Err(UploadReport::Refused {
                code: outcome.code.to_owned(),
                params: outcome.params,
                message: outcome.message.unwrap_or_default(),
            }));
        }
    };
    let shown = match destination.trim_matches('/') {
        "" => folder.clone(),
        around => format!("{around}/{folder}"),
    };
    Ok(Ok(RemoteFolder { folder, shown }))
}

#[cfg(test)]
mod tests {
    use super::{ObjectRemote, parse_object_remote};

    #[test]
    fn an_object_remote_names_its_profile_first() {
        assert_eq!(
            parse_object_remote("object-storage:0199aa00-0000-7000-8000-000000000001/media/in"),
            Some(ObjectRemote {
                profile_id: "0199aa00-0000-7000-8000-000000000001",
                destination: "media/in",
            })
        );
        // A profile bound to a bucket needs nothing after the slash.
        assert_eq!(
            parse_object_remote("object-storage:0199aa00-0000-7000-8000-000000000001/"),
            Some(ObjectRemote {
                profile_id: "0199aa00-0000-7000-8000-000000000001",
                destination: "",
            })
        );
    }

    #[test]
    fn other_remotes_are_left_to_their_own_path() {
        assert_eq!(parse_object_remote("gdrive:downloads"), None);
        assert_eq!(parse_object_remote("plugin:abc/https://dav.example"), None);
        assert_eq!(parse_object_remote("object-storage:/bucket"), None);
    }
}
