//! Upload destination plugins (RD-090-17).
//!
//! The half that knows about WebAssembly. `rd-extract` sees only the trait it defines, the
//! same arrangement the post-processing steps use, so its upload step stays testable without
//! a runtime and the commit-before-delete rule stays in one place: here.

use std::{path::Path, sync::Arc};

use anyhow::Result;
use async_trait::async_trait;
use rd_core::{Failure, MessageParams};
use rd_extract::{StorageUpload, StorageUploader, UploadProgress, UploadReport};
use rd_plugin_host::extension::{SourceState, StoragePlugin, Upload, UploadOutcome};

use crate::PluginSet;

/// The installed upload destinations, newest version of each.
pub type StorageDestinations = PluginSet<StoragePlugin>;

/// What a destination looks like to whoever is choosing one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UploadDestinationInfo {
    pub plugin_id: String,
    pub name: String,
    pub version: String,
}

impl StorageDestinations {
    /// Every installed destination, sorted by name.
    #[must_use]
    pub fn list(&self) -> Vec<UploadDestinationInfo> {
        self.by_name()
            .into_iter()
            .map(|destination| UploadDestinationInfo {
                plugin_id: destination.manifest.id.to_string(),
                name: destination.manifest.name.clone(),
                version: destination.manifest.version.clone(),
            })
            .collect()
    }
}

#[async_trait]
impl StorageUploader for StorageDestinations {
    fn installed(&self, plugin_id: &str) -> bool {
        self.contains(plugin_id)
    }

    async fn upload(&self, plugin_id: &str, upload: StorageUpload<'_>) -> Result<UploadReport> {
        let Some(destination) = self.get(plugin_id) else {
            anyhow::bail!("no installed upload destination with id {plugin_id}");
        };
        let mut uploaded = Vec::new();
        // Every size before the first byte moves. A plugin reports progress within the file
        // it is sending, and a display fed that number alone would walk back to zero at every
        // file boundary; what the person is waiting for is the package.
        let mut sizes = Vec::with_capacity(upload.files.len());
        for file in upload.files {
            // A file that cannot be measured is not an empty one: the destination confirms a
            // file by this number (RD-1650-10).
            match size_of(upload.directory, file).await {
                Ok(size) => sizes.push(size),
                Err(error) => {
                    return Ok(UploadReport::Failed {
                        message: format!("{file}: {error}"),
                    });
                }
            }
        }
        let package = sizes.iter().sum::<u64>();
        let mut sent = 0_u64;
        for (file, size) in upload.files.iter().zip(sizes) {
            let source = SourceState::new(
                upload.handle.to_owned(),
                upload.directory.to_path_buf(),
                upload.files.to_vec(),
            )
            .with_progress(package_progress(
                Arc::clone(&upload.progress),
                sent,
                package,
            ))
            // The upload limit (RD-150-15), paced on the plugin's reads of the package.
            .with_bandwidth(upload.bandwidth.clone());
            let outcome = destination
                .plugin
                .put(
                    source,
                    Upload {
                        file_name: file,
                        size,
                        destination: upload.destination,
                        username: upload.username,
                        secret_ref: upload.secret_ref,
                        checkpoint: None,
                    },
                )
                .await?;
            match outcome {
                UploadOutcome::Complete { remote_id } => {
                    // Commit before delete: the destination is asked, separately, whether it
                    // really holds what it just said it accepted. Without this a server that
                    // answered 201 and stored nothing would take the only copy with it — the
                    // exact gap `rclone move` leaves open, and the reason `verify` exists.
                    let Some(remote_id) = remote_id else {
                        return Ok(UploadReport::Failed {
                            message: format!("{file}: the destination named nothing to verify"),
                        });
                    };
                    match destination
                        .plugin
                        .verify(
                            upload.handle,
                            &remote_id,
                            upload.username,
                            upload.secret_ref,
                        )
                        .await
                    {
                        // What was confirmed is the size measured before the upload; a file
                        // that has another one by now is not what the destination holds.
                        Ok(true) => match size_of(upload.directory, file).await {
                            Ok(now) if now == size => uploaded.push(file.clone()),
                            _ => {
                                return Ok(UploadReport::Failed {
                                    message: format!("{file}: it changed during the upload"),
                                });
                            }
                        },
                        Ok(false) => {
                            return Ok(UploadReport::Failed {
                                message: format!("{file}: the destination does not hold it"),
                            });
                        }
                        Err(error) => {
                            let message = error.to_string();
                            let (code, params) = error
                                .downcast::<Failure>()
                                .map(|failure| (failure.code, failure.params))
                                .unwrap_or_default();
                            return Ok(refusal(
                                destination.manifest.message_slug(),
                                file,
                                message,
                                code,
                                params,
                            ));
                        }
                    }
                }
                UploadOutcome::Stopped { .. } => return Ok(UploadReport::Stopped),
                UploadOutcome::Failed {
                    message,
                    code,
                    params,
                } => {
                    return Ok(refusal(
                        destination.manifest.message_slug(),
                        file,
                        message,
                        code,
                        params,
                    ));
                }
            }
            sent += size;
        }
        Ok(UploadReport::Verified { files: uploaded })
    }
}

/// The length of one file of the package.
async fn size_of(directory: &Path, file: &str) -> std::io::Result<u64> {
    Ok(tokio::fs::metadata(directory.join(file)).await?.len())
}

/// How a refusal of the plugin is reported.
///
/// A code of the plugin's own namespace goes on to the step, with the file it is about as a
/// parameter. Any other code belongs to the host and says nothing about the upload; its text is
/// the detail of the general failure, as every text was before (RD-1650-10).
fn refusal(
    slug: &str,
    file: &str,
    message: String,
    code: Option<String>,
    mut params: MessageParams,
) -> UploadReport {
    let message = format!("{file}: {message}");
    let own = code.filter(|code| {
        code.strip_prefix(slug)
            .is_some_and(|rest| !slug.is_empty() && rest.starts_with('.'))
    });
    match own {
        Some(code) => {
            params.insert("file".to_owned(), file.to_owned());
            UploadReport::Refused {
                code,
                params,
                message,
            }
        }
        None => UploadReport::Failed { message },
    }
}

/// Turns one file's progress into the package's, for the caller that started the upload.
///
/// `before` is what earlier files already contributed and `package` the size of all of them;
/// the guest's own total is dropped, because it describes the file and the caller is showing
/// the package. A package of no measurable size reports no total rather than a made-up one.
fn package_progress(
    progress: UploadProgress,
    before: u64,
    package: u64,
) -> impl Fn(u64, Option<u64>) + Send + Sync + 'static {
    move |done, _file| {
        progress(
            before.saturating_add(done),
            (package > 0).then_some(package),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::{Arc, MessageParams, UploadProgress, UploadReport, package_progress, refusal};

    #[test]
    fn only_a_code_of_the_plugins_own_reaches_the_step() {
        let report = |code: &str| {
            refusal(
                "webdav_storage",
                "a.bin",
                "too large".to_owned(),
                Some(code.to_owned()),
                MessageParams::new(),
            )
        };
        assert_eq!(
            report("webdav_storage.file_too_large"),
            UploadReport::Refused {
                code: "webdav_storage.file_too_large".to_owned(),
                params: MessageParams::from([("file".to_owned(), "a.bin".to_owned())]),
                message: "a.bin: too large".to_owned(),
            }
        );
        for foreign in ["plugin.http_error", "webdav_storage_two.failed"] {
            assert_eq!(
                report(foreign),
                UploadReport::Failed {
                    message: "a.bin: too large".to_owned()
                }
            );
        }
    }

    /// What the caller's progress closure was handed, in order.
    type Seen = Arc<Mutex<Vec<(u64, Option<u64>)>>>;

    #[test]
    fn the_second_file_continues_where_the_first_one_stopped() {
        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        let progress: UploadProgress =
            Arc::new(move |done, total| recorded.lock().expect("seen").push((done, total)));

        // Two files of 100 bytes. The second one reporting 40 of its own bytes is 140 of the
        // package, not 40 of it again.
        package_progress(Arc::clone(&progress), 0, 200)(100, Some(100));
        package_progress(Arc::clone(&progress), 100, 200)(40, Some(100));

        assert_eq!(
            *seen.lock().expect("seen"),
            [(100, Some(200)), (140, Some(200))]
        );
    }

    #[test]
    fn a_package_of_unknown_size_reports_no_total() {
        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        let progress: UploadProgress =
            Arc::new(move |done, total| recorded.lock().expect("seen").push((done, total)));

        package_progress(progress, 0, 0)(7, Some(7));

        assert_eq!(*seen.lock().expect("seen"), [(7, None)]);
    }
}
