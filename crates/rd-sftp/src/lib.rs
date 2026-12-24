//! SFTP transfer source (RD-060-02).
//!
//! Provides the scheduler runner for `DownloadKind::Sftp` and the probe the LinkGrabber
//! uses to turn an `sftp://` link into a reviewable directory listing.
//!
//! Bastion/jump-host chaining is deliberately out of scope, as RD-060-02 permits: `russh`
//! can forward a channel, but doing it properly needs a second host-key trust decision per
//! hop, and half of that is worse than none.

#![warn(unreachable_pub)]

mod client;
mod error;
mod hostkey;
mod listing;
mod mirror;
mod runner;
mod socket;

use std::{sync::Arc, time::Duration};

use anyhow::Result;
use rd_core::remote_path::{file_name, normalize, parent};
use rd_core::{
    Failure, RemoteCredential, RemoteCredentialId, RemoteListing, RemoteTarget, SshHostKey,
};
use rd_db::Database;
use rd_secrets::SecretStore;

pub use error::{
    AGENT_UNAVAILABLE, AUTH_FAILED, CONNECT_FAILED, FILE_CHANGED, KEY_INVALID, LISTING_TOO_LARGE,
    NO_CREDENTIAL, NO_USERNAME, PATH_NOT_FOUND, UNSAFE_PATH,
};
pub use hostkey::{
    HOST_KEY_CHANGED, HOST_KEY_LOOKUP_FAILED, HOST_KEY_UNKNOWN, HOST_KEY_UNSUPPORTED,
};
pub use runner::SftpRunner;

/// Live remote settings shared between the API handlers and the runner.
pub use rd_transfer_file::SharedRemoteSettings;

/// What a link turned out to be.
pub enum Probed {
    Resolved(Box<RemoteListing>),
    Failed(Failure),
}

/// Everything the probe and the runner need to reach a server.
#[derive(Clone)]
pub struct SftpService {
    database: Database,
    secrets: SecretStore,
    settings: rd_transfer_file::LiveRemoteSettings,
}

impl SftpService {
    #[must_use]
    pub fn new(database: Database, secrets: SecretStore, settings: SharedRemoteSettings) -> Self {
        Self {
            database,
            secrets,
            settings: rd_transfer_file::LiveRemoteSettings::new(settings),
        }
    }

    pub(crate) const fn database(&self) -> &Database {
        &self.database
    }

    pub(crate) fn max_parallel(&self) -> usize {
        self.settings.max_parallel()
    }

    pub(crate) fn timeout(&self) -> Duration {
        self.settings.timeout()
    }

    fn auto_trust(&self) -> bool {
        self.settings
            .settings()
            .try_read()
            .is_ok_and(|settings| settings.remote_ssh_auto_trust)
    }

    /// Opens an authenticated session for a link, recording a first-sighting host key when
    /// `remote_ssh_auto_trust` allowed one through. Held to `guard` when a stranger's
    /// document or page proposed the link (RD-150-03).
    pub(crate) async fn connect(
        &self,
        pinned: Option<RemoteCredentialId>,
        target: &RemoteTarget,
        guard: Option<&rd_http::AddressPolicy>,
    ) -> Result<Result<client::Connection, Failure>> {
        let credential = rd_transfer_file::credential_for(&self.database, pinned, target).await?;
        let Some(credential) = credential else {
            return Ok(Err(error::no_credential(&target.host)));
        };
        self.connect_with(&credential, guard).await
    }

    /// Opens an authenticated session for one specific stored login.
    pub(crate) async fn connect_with(
        &self,
        credential: &RemoteCredential,
        guard: Option<&rd_http::AddressPolicy>,
    ) -> Result<Result<client::Connection, Failure>> {
        match self.session_with(credential, guard).await? {
            Ok(session) => Ok(client::Connection::open(session).await),
            Err(failure) => Ok(Err(failure)),
        }
    }

    /// Connects, checks the host key and signs in with one stored login.
    async fn session_with(
        &self,
        credential: &RemoteCredential,
        guard: Option<&rd_http::AddressPolicy>,
    ) -> Result<Result<client::SshSession, Failure>> {
        let password = self.secret(credential.secret_ref.as_deref()).await?;
        let private_key = self.secret(credential.key_ref.as_deref()).await?;
        let passphrase = self.secret(credential.passphrase_ref.as_deref()).await?;
        let Some(confirmed) = self.confirmed_algorithms(credential).await else {
            return Ok(Err(
                hostkey::Rejection::LookupFailed.into_failure(&credential.host, credential.port)
            ));
        };
        let database = self.database.clone();
        let host = credential.host.clone();
        let port = credential.port;
        // The trust lookup runs inside the key-exchange callback, which is synchronous from
        // russh's point of view, so the verdict is resolved through a blocking bridge onto
        // the same runtime rather than by holding the store open across the handshake.
        let verdict = Arc::new(move |offered: &hostkey::OfferedKey| {
            let database = database.clone();
            let host = host.clone();
            let algorithm = offered.algorithm.clone();
            let fingerprint = offered.fingerprint.clone();
            tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current().block_on(async move {
                    database
                        .ssh_host_key_verdict(&host, port, &algorithm, &fingerprint)
                        .await
                        .map_err(|error| {
                            tracing::warn!(%host, %error, "the stored SSH host keys could not be read");
                        })
                        .ok()
                })
            })
        });
        let spec = client::ConnectSpec {
            credential,
            password: password.as_ref(),
            private_key: private_key.as_ref(),
            passphrase: passphrase.as_ref(),
            auto_trust: self.auto_trust(),
            timeout: self.timeout(),
            confirmed: &confirmed,
            guard,
        };
        match client::connect(spec, verdict).await? {
            Ok((session, offered)) => {
                // Persist what auto-trust accepted, so a later change is still detected.
                self.database
                    .trust_ssh_host_key(SshHostKey {
                        host: credential.host.clone(),
                        port: credential.port,
                        algorithm: offered.algorithm,
                        fingerprint: offered.fingerprint,
                        first_seen: rd_core::Timestamp::now(),
                    })
                    .await?;
                Ok(Ok(session))
            }
            Err(failure) => Ok(Err(failure)),
        }
    }

    /// The algorithms of the host keys confirmed for a login's server; `None` when the trust
    /// store could not be read.
    async fn confirmed_algorithms(&self, credential: &RemoteCredential) -> Option<Vec<String>> {
        let keys = self
            .database
            .list_ssh_host_keys()
            .await
            .map_err(|error| {
                tracing::warn!(host = %credential.host, %error, "the stored SSH host keys could not be read");
            })
            .ok()?;
        Some(
            keys.into_iter()
                .filter(|key| key.host == credential.host && key.port == credential.port)
                .map(|key| key.algorithm)
                .collect(),
        )
    }

    async fn secret(&self, reference: Option<&str>) -> Result<Option<secrecy::SecretString>> {
        match reference {
            Some(reference) => Ok(Some(self.secrets.get(reference).await?)),
            None => Ok(None),
        }
    }

    /// Resolves one link into the listing the LinkGrabber reviews. `guard` is the address
    /// rule of a link a document or a page proposed; the connection keeps to it.
    pub async fn probe(
        &self,
        target: &RemoteTarget,
        pinned: Option<RemoteCredentialId>,
        guard: Option<&rd_http::AddressPolicy>,
    ) -> Result<(Probed, Option<RemoteCredentialId>)> {
        let credential = rd_transfer_file::credential_for(&self.database, pinned, target).await?;
        let Some(credential) = credential else {
            return Ok((Probed::Failed(error::no_credential(&target.host)), None));
        };
        let session = match self.session_with(&credential, guard).await? {
            Ok(session) => session,
            Err(failure) => return Ok((Probed::Failed(failure), None)),
        };
        let connection = match client::Connection::open_raw(session).await {
            Ok(connection) => connection,
            Err(failure) => return Ok((Probed::Failed(failure), None)),
        };
        let probed = self.probe_on(&connection.sftp, target).await?;
        Ok((probed, Some(credential.id)))
    }

    async fn probe_on(
        &self,
        sftp: &russh_sftp::client::RawSftpSession,
        target: &RemoteTarget,
    ) -> Result<Probed> {
        let path = normalize(&target.path);
        let metadata = match sftp.stat(path.clone()).await {
            Ok(answer) => answer.attrs,
            Err(error) => return Ok(Probed::Failed(error::classify_sftp(&error))),
        };
        if metadata.is_dir() {
            // Resolve the path the server actually means, so a relative or symlinked
            // directory is walked under its real name.
            let resolved = sftp.realpath(path.clone()).await.ok();
            let root = resolved
                .and_then(|name| name.files.into_iter().next())
                .map_or(path, |file| file.filename);
            return match listing::walk(sftp, &root).await {
                Ok(listing) => Ok(Probed::Resolved(Box::new(listing))),
                Err(error) if error.is::<listing::ListingTooLarge>() => {
                    Ok(Probed::Failed(error::listing_too_large()))
                }
                Err(error) => Err(error),
            };
        }
        let name = file_name(&path);
        if !rd_core::is_safe_relative_path(&name) {
            return Ok(Probed::Failed(Failure::coded(
                rd_core::FailureKind::Permanent,
                error::UNSAFE_PATH,
                "The remote file name cannot be stored safely",
            )));
        }
        Ok(Probed::Resolved(Box::new(RemoteListing {
            root: parent(&path),
            single_file: true,
            entries: vec![rd_core::RemoteEntry {
                path: name,
                is_dir: false,
                size: listing::size_of(&metadata),
                modified: listing::modified_at(&metadata),
                etag: None,
            }],
            truncated: None,
            supports_resume: true,
        })))
    }

    /// Checks that a stored login can reach its server and log in, for the settings UI.
    pub async fn test_credential(&self, credential: &RemoteCredential) -> Result<Option<Failure>> {
        match self.connect_with(credential, None).await? {
            Ok(_) => Ok(None),
            Err(failure) => Ok(Some(failure)),
        }
    }
}

/// Builds the runner registered with the scheduler.
#[must_use]
pub fn build(service: SftpService) -> Arc<dyn rd_scheduler::ExternalRunner> {
    Arc::new(SftpRunner::new(service))
}

#[cfg(test)]
mod tests {
    use super::{file_name, normalize, parent};

    #[test]
    fn paths_normalize_to_a_server_absolute_form() {
        assert_eq!(normalize("/srv/a.bin"), "/srv/a.bin");
        assert_eq!(normalize("/srv/"), "/srv");
        assert_eq!(normalize(""), "/");
    }

    #[test]
    fn file_and_parent_split_the_path() {
        assert_eq!(file_name("/srv/dir/a.bin"), "a.bin");
        assert_eq!(parent("/srv/dir/a.bin"), "/srv/dir");
        assert_eq!(parent("/a.bin"), "/");
    }
}
