//! Opening an authenticated SFTP session.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use rd_core::{Failure, RemoteAuthMode, RemoteCredential};
use rd_db::HostKeyVerdict;
use russh::client::{self, Handle};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate, decode_secret_key};
use russh_sftp::client::SftpSession;
use secrecy::{ExposeSecret, SecretString};

use crate::error;
use crate::hostkey::{self, Observed, Rejection};

/// What the trust store says about an offered key; `None` when it could not be read.
pub(crate) type Lookup = dyn Fn(&hostkey::OfferedKey) -> Option<HostKeyVerdict> + Send + Sync;

/// The `russh` callback side of host-key checking.
///
/// It only records what it saw; the decision text is produced by the caller, because a
/// `false` here becomes an opaque protocol error that cannot explain itself.
pub(crate) struct HostKeyHandler {
    verdict: Arc<Lookup>,
    auto_trust: bool,
    observed: Observed,
    /// For the log line naming the key exchange.
    host: String,
}

impl client::Handler for HostKeyHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let decision = match hostkey::describe(server_public_key) {
            Ok(offered) => match (self.verdict)(&offered) {
                Some(verdict) => hostkey::decide(&verdict, offered, self.auto_trust),
                None => Err(Rejection::LookupFailed),
            },
            Err(rejection) => Err(rejection),
        };
        let accepted = decision.is_ok();
        *self
            .observed
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(decision);
        Ok(accepted)
    }

    /// Names the key exchange at `debug` (RD-1580-22). The shared secret stays unread.
    async fn kex_done(
        &mut self,
        _shared_secret: Option<&[u8]>,
        names: &russh::Names,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        tracing::debug!(
            host = %self.host,
            key_exchange = names.kex.as_ref(),
            "SSH key exchange finished"
        );
        Ok(())
    }
}

/// The SSH client's configuration. The key exchanges are russh's own order, which offers the
/// hybrid `mlkem768x25519-sha256` first and keeps the classical ones for a server without it.
fn config(timeout: Duration) -> client::Config {
    client::Config {
        inactivity_timeout: Some(timeout),
        ..client::Config::default()
    }
}

/// An authenticated SSH connection with its SFTP subsystem open.
pub(crate) struct Connection {
    /// Held so the SSH transport outlives the SFTP session running on it.
    _session: Handle<HostKeyHandler>,
    pub sftp: SftpSession,
}

/// Everything needed to reach one server.
pub(crate) struct ConnectSpec<'a> {
    pub credential: &'a RemoteCredential,
    pub password: Option<&'a SecretString>,
    pub private_key: Option<&'a SecretString>,
    pub passphrase: Option<&'a SecretString>,
    pub auto_trust: bool,
    pub timeout: Duration,
    /// The address rule of a link a stranger's document or page proposed (RD-150-03): the
    /// host is resolved once, every address checked, and the socket opened to exactly those.
    pub guard: Option<&'a rd_http::AddressPolicy>,
}

/// Connects, verifies the host key and authenticates.
///
/// Returns the observed host key alongside the connection so the caller can record a
/// first sighting that `auto_trust` allowed through.
pub(crate) async fn connect(
    spec: ConnectSpec<'_>,
    verdict: Arc<Lookup>,
) -> Result<Result<(Connection, hostkey::OfferedKey), Failure>> {
    let credential = spec.credential;
    let user = match login_user(credential) {
        Ok(user) => user,
        Err(failure) => return Ok(Err(failure)),
    };
    let observed: Observed = Arc::new(Mutex::new(None));
    let handler = HostKeyHandler {
        verdict,
        auto_trust: spec.auto_trust,
        observed: Arc::clone(&observed),
        host: credential.host.clone(),
    };
    let config = Arc::new(config(spec.timeout));
    let addresses =
        match rd_http::socket_addresses(spec.guard, &credential.host, credential.port).await {
            Ok(addresses) => addresses,
            Err(refused) if rd_http::refusal_in(&refused).is_some() => {
                return Ok(Err(rd_core::Failure::coded(
                    rd_core::FailureKind::Permanent,
                    rd_core::CODE_INTERNAL_ADDRESS,
                    "The SSH server points at an address a link from elsewhere may not reach",
                )));
            }
            Err(_) => {
                return Ok(Err(rd_core::Failure::coded(
                    rd_core::FailureKind::Transient {
                        retry_after_seconds: None,
                    },
                    error::CONNECT_FAILED,
                    "The SSH server's name could not be resolved",
                )));
            }
        };

    let connected = tokio::time::timeout(
        spec.timeout,
        client::connect(config, addresses.as_slice(), handler),
    )
    .await;
    let mut session = match connected {
        Ok(Ok(session)) => session,
        Ok(Err(error)) => {
            // A refused host key surfaces here as a generic protocol error; the handler's
            // note says what actually happened, so it wins over the transport message.
            if let Some(Err(rejection)) = take(&observed) {
                return Ok(Err(
                    rejection.into_failure(&credential.host, credential.port)
                ));
            }
            return Ok(Err(error::classify_transport(&error)));
        }
        Err(_) => {
            return Ok(Err(rd_core::Failure::coded(
                rd_core::FailureKind::Transient {
                    retry_after_seconds: None,
                },
                error::CONNECT_FAILED,
                "The SSH server did not answer in time",
            )));
        }
    };
    let Some(Ok(offered)) = take(&observed) else {
        // Defensive: a connection that came up without the callback recording an accepted
        // key would mean the trust check was bypassed.
        return Ok(Err(rd_core::Failure::coded(
            rd_core::FailureKind::Permanent,
            hostkey::HOST_KEY_UNKNOWN,
            "The SSH host key was not verified",
        )));
    };

    if let Err(failure) = authenticate(&mut session, user, &spec).await? {
        return Ok(Err(failure));
    }

    let channel = match session.channel_open_session().await {
        Ok(channel) => channel,
        Err(error) => return Ok(Err(error::classify_transport(&error))),
    };
    if let Err(error) = channel.request_subsystem(true, "sftp").await {
        return Ok(Err(error::classify_transport(&error)));
    }
    let sftp = match SftpSession::new(channel.into_stream()).await {
        Ok(sftp) => sftp,
        Err(error) => return Ok(Err(error::classify_sftp(&error))),
    };
    Ok(Ok((
        Connection {
            _session: session,
            sftp,
        },
        offered,
    )))
}

/// The SSH user a credential signs in as.
///
/// A credential without one is refused before anything is sent (audit 2026-10-05, S23): the
/// fallback to `root` offered the stored password or key to the one account a server guards
/// most, and a misconfigured entry is better named than guessed at.
fn login_user(credential: &RemoteCredential) -> Result<&str, Failure> {
    credential
        .username
        .as_deref()
        .filter(|user| !user.trim().is_empty())
        .ok_or_else(error::no_username)
}

/// Runs the authentication method the credential asks for.
async fn authenticate(
    session: &mut Handle<HostKeyHandler>,
    user: &str,
    spec: &ConnectSpec<'_>,
) -> Result<Result<(), Failure>> {
    let authenticated = match spec.credential.auth_mode {
        RemoteAuthMode::Password | RemoteAuthMode::Anonymous => {
            let password = spec
                .password
                .map_or_else(String::new, |value| value.expose_secret().to_owned());
            match session.authenticate_password(user, password).await {
                Ok(result) => result.success(),
                Err(error) => return Ok(Err(error::classify_transport(&error))),
            }
        }
        RemoteAuthMode::PrivateKey => {
            let Some(pem) = spec.private_key else {
                return Ok(Err(error::key_invalid()));
            };
            let passphrase = spec.passphrase.map(|value| value.expose_secret());
            let Ok(key) = decode_secret_key(pem.expose_secret(), passphrase) else {
                return Ok(Err(error::key_invalid()));
            };
            let hash = match rsa_hash(session, key.algorithm().is_rsa()).await {
                Ok(hash) => hash,
                Err(error) => return Ok(Err(error::classify_transport(&error))),
            };
            let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
            match session.authenticate_publickey(user, key).await {
                Ok(result) => result.success(),
                Err(error) => return Ok(Err(error::classify_transport(&error))),
            }
        }
        RemoteAuthMode::Agent => return agent_authenticate(session, user).await,
    };
    if authenticated {
        Ok(Ok(()))
    } else {
        Ok(Err(rd_core::Failure::coded(
            rd_core::FailureKind::AuthRequired,
            error::AUTH_FAILED,
            "The SSH server rejected the login",
        )))
    }
}

/// The signature hash an RSA key signs with: the strongest `rsa-sha2-*` the server lists in its
/// `server-sig-algs` (RFC 8308, 8332).
///
/// `None` is russh's legacy `ssh-rsa` (SHA-1), which OpenSSH 8.8 and later refuse; it stays only
/// for a server that names nothing better or sends no list at all, the way OpenSSH's own client
/// falls back. For any other key type the hash is ignored, so the server is not asked.
async fn rsa_hash(
    session: &Handle<HostKeyHandler>,
    is_rsa: bool,
) -> Result<Option<HashAlg>, russh::Error> {
    if !is_rsa {
        return Ok(None);
    }
    Ok(session.best_supported_rsa_hash().await?.flatten())
}

/// An agent connection with its transport boxed away, so the Unix socket and the Windows named
/// pipe reach [`agent_authenticate`] as one type.
type DynAgentClient = russh::keys::agent::client::AgentClient<
    Box<dyn russh::keys::agent::client::AgentStream + Send + Unpin>,
>;

/// Connects to the SSH agent the way the platform exposes it: a Unix socket named by
/// `SSH_AUTH_SOCK`, or on Windows a named pipe — OpenSSH's, or Pageant for the PuTTY family.
#[cfg(unix)]
async fn connect_agent() -> Option<DynAgentClient> {
    russh::keys::agent::client::AgentClient::connect_env()
        .await
        .ok()
        .map(russh::keys::agent::client::AgentClient::dynamic)
}

#[cfg(windows)]
async fn connect_agent() -> Option<DynAgentClient> {
    /// Where Windows' own OpenSSH agent listens; unlike on Unix there is no environment
    /// variable for it, the path is fixed.
    const OPENSSH_AGENT_PIPE: &str = r"\\.\pipe\openssh-ssh-agent";

    // A relay (Git Bash, a WSL forwarder) can name a different pipe, so honour SSH_AUTH_SOCK
    // first — but fall through rather than give up if it names something unopenable, otherwise a
    // stale variable would hide a perfectly good agent.
    let candidates = std::env::var_os("SSH_AUTH_SOCK")
        .into_iter()
        .chain(std::iter::once(std::ffi::OsString::from(
            OPENSSH_AGENT_PIPE,
        )));
    for pipe in candidates {
        if let Ok(agent) = russh::keys::agent::client::AgentClient::connect_named_pipe(pipe).await {
            return Some(agent.dynamic());
        }
    }
    russh::keys::agent::client::AgentClient::connect_pageant()
        .await
        .ok()
        .map(russh::keys::agent::client::AgentClient::dynamic)
}

/// Tries every identity the running SSH agent offers, in the order it lists them.
async fn agent_authenticate(
    session: &mut Handle<HostKeyHandler>,
    user: &str,
) -> Result<Result<(), Failure>> {
    let Some(mut agent) = connect_agent().await else {
        return Ok(Err(error::agent_unavailable()));
    };
    let Ok(identities) = agent.request_identities().await else {
        return Ok(Err(error::agent_unavailable()));
    };
    if identities.is_empty() {
        return Ok(Err(error::agent_unavailable()));
    }
    // One hash for every RSA identity; for any other key type russh ignores it.
    let any_rsa = identities.iter().any(|identity| {
        matches!(identity, russh::keys::agent::AgentIdentity::PublicKey { key, .. }
            if key.algorithm().is_rsa())
    });
    let hash = match rsa_hash(session, any_rsa).await {
        Ok(hash) => hash,
        Err(error) => return Ok(Err(error::classify_transport(&error))),
    };
    for identity in identities {
        let russh::keys::agent::AgentIdentity::PublicKey { key, .. } = identity else {
            // Certificate identities need a different auth flow; skip rather than fail, so
            // one unusable entry does not shadow a usable one further down the list.
            continue;
        };
        match session
            .authenticate_publickey_with(user, key, hash, &mut agent)
            .await
        {
            Ok(result) if result.success() => return Ok(Ok(())),
            // A single identity being refused is normal; the agent commonly holds several.
            Ok(_) | Err(_) => {}
        }
    }
    Ok(Err(rd_core::Failure::coded(
        rd_core::FailureKind::AuthRequired,
        error::AUTH_FAILED,
        "No identity offered by the SSH agent was accepted",
    )))
}

fn take(observed: &Observed) -> Option<Result<hostkey::OfferedKey, Rejection>> {
    observed
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take()
}

#[cfg(test)]
mod tests {
    use rd_core::{FailureKind, RemoteAuthMode, RemoteCredential, RemoteProtocol, Timestamp};

    use super::{config, login_user};

    /// RD-1580-22: russh's order is a matter of its features; this is what the service relies on.
    #[test]
    fn the_hybrid_key_exchange_is_offered_first() {
        let config = config(std::time::Duration::from_secs(1));
        let offered: Vec<&str> = config.preferred.kex.iter().map(AsRef::as_ref).collect();
        assert_eq!(
            offered.first(),
            Some(&"mlkem768x25519-sha256"),
            "{offered:?}"
        );
        assert!(offered.contains(&"curve25519-sha256"), "{offered:?}");
    }

    fn credential(username: Option<&str>) -> RemoteCredential {
        RemoteCredential {
            id: rd_core::RemoteCredentialId::new(),
            name: "server".to_owned(),
            protocol: RemoteProtocol::Sftp,
            host: "sftp.example".to_owned(),
            port: 22,
            username: username.map(str::to_owned),
            auth_mode: RemoteAuthMode::Password,
            passive: true,
            secret_ref: None,
            key_ref: None,
            passphrase_ref: None,
            has_secret: true,
            has_key: false,
            has_passphrase: false,
            enabled: true,
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        }
    }

    /// Audit 2026-10-05, S23: no user name is a refusal with its own code, never `root`.
    #[test]
    fn a_login_without_a_user_name_is_refused_rather_than_sent_as_root() {
        for username in [None, Some(""), Some("  ")] {
            let failure = login_user(&credential(username)).expect_err("refused");
            assert_eq!(failure.code.as_deref(), Some(crate::error::NO_USERNAME));
            assert_eq!(failure.category, FailureKind::AuthRequired);
            assert!(!failure.category.is_retryable());
        }
        assert_eq!(login_user(&credential(Some("tester"))).ok(), Some("tester"));
    }
}
