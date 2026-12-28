use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};

use anyhow::Result;
use rd_core::{AccountId, AuthProfileId, ProxyProfile, ProxyProfileId};
use reqwest::{Client, cookie::Jar};
use secrecy::SecretString;
use tokio::sync::RwLock;

use crate::ClientRenewal;

mod build;

use build::build_client;

/// Clients built for one consented replay or one stranger's mirror that the pool keeps at
/// most; the oldest goes first. Each such key is new with every replay scope and every
/// address rule, so without a bound they stayed until process exit (audit 1.9.1, TR-16). A
/// transfer that still holds an evicted client keeps it; only the pool forgets it.
const MAX_SCOPED_CLIENTS: usize = 32;

/// Global fallback proxy and TLS roots shared by resolver and transfer clients.
#[derive(Clone, Debug, Default)]
pub struct NetworkDefaults {
    pub global_proxy_profile_id: Option<ProxyProfileId>,
    pub custom_ca_pem: Vec<Vec<u8>>,
    pub tls_revision: u64,
}

pub type SharedNetworkDefaults = Arc<RwLock<NetworkDefaults>>;

/// Stable cache key for a reqwest client.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ClientKey {
    pub proxy_profile_id: Option<ProxyProfileId>,
    pub account_id: Option<AccountId>,
    /// Secret reference of the imported cookies; replacing them yields a new client.
    pub cookie_ref: Option<String>,
    /// Set only when a profile contributes client-wide material (cookies or a client
    /// certificate). `Basic`/`Bearer` travel as per-request headers and never fragment
    /// the pool.
    pub auth_profile_id: Option<AuthProfileId>,
    /// The profile's `updated_at` in milliseconds. Keying on the revision rather than the
    /// secret reference also catches scope edits, which change the baked-in redirect
    /// policy, and keeps opaque references out of the pool's `Debug` output.
    pub auth_revision: i64,
    /// Hash of the approved origin set of a consented replay.
    ///
    /// The redirect policy is baked into a client, so two transfers with different approved
    /// origins must not share one. `None` for every ordinary download, which keeps the pool
    /// exactly as fragmented as it was before replay existed.
    pub replay_scope: Option<u64>,
    pub tls_revision: u64,
    /// The address rule of a request made on a stranger's word — a Metalink's mirror
    /// (RD-150-03). Such a client resolves names through [`crate::GuardedResolver`] and
    /// follows no redirect to an address the rule refuses. `None` for every ordinary download.
    pub address_policy: Option<crate::AddressPolicy>,
}

/// Decrypted proxy credentials, held while a client is built and as long as a transfer may still
/// need another one like it ([`ClientRenewal`]).
pub struct ProxyCredentials {
    pub username: String,
    pub password: SecretString,
}

/// Client-wide material contributed by an auth profile.
pub struct AuthMaterial {
    /// Private key and certificate chain as one PEM bundle.
    pub identity_pem: SecretString,
}

/// Inputs required to construct an isolated HTTP client.
pub struct ClientContext {
    pub key: ClientKey,
    pub proxy: Option<ProxyProfile>,
    pub proxy_credentials: Option<ProxyCredentials>,
    pub cookie_jar: Arc<Jar>,
    pub custom_ca_pem: Vec<Vec<u8>>,
    /// Client certificate plus the scope it is confined to.
    pub auth: Option<AuthMaterial>,
    /// Origins a consented replay may follow redirects into.
    pub replay_scope: Option<Arc<crate::ReplayScope>>,
}

/// Reuses clients without allowing proxy, cookies, credentials or TLS roots to bleed
/// between accounts and profiles.
#[derive(Clone, Default)]
pub struct ClientPool {
    clients: Arc<RwLock<HashMap<ClientKey, Pooled>>>,
    /// The keys of [`MAX_SCOPED_CLIENTS`] in the order they were added. Only touched while
    /// `clients` is held for writing.
    scoped: Arc<Mutex<VecDeque<ClientKey>>>,
    /// The cookie jar each client is built with, keyed by [`ClientKey::jar_key`].
    ///
    /// A plugin's requests carry an address rule and a download's do not, so the two get
    /// different clients — but a hoster sets its session cookies while the plugin resolves and
    /// wants them back on the download, which until the rule existed was the same client. The
    /// jar is therefore shared by every client that differs only in its address rule. Only
    /// touched while `clients` is held for writing, or before a client is built.
    jars: Arc<Mutex<HashMap<ClientKey, Arc<Jar>>>>,
}

/// What a pooled client does with a compressed response body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BodyEncoding {
    /// Decoded, for a plugin's request: a page or an API answer is read as text.
    Decoded,
    /// Handed over as the server sent it, for a transfer (RD-1560-04). A range is a slice of
    /// the file as stored; a server that labels a `.tar.gz` `Content-Encoding: gzip` would
    /// otherwise have its decoded bytes written at the encoded offsets.
    AsSent,
    /// The same for a transfer whose account goes into the address (RD-1630-08): no cookie is
    /// kept or sent. A server could otherwise put what it was sent into a cookie, which goes
    /// along to a sibling host and over `http`.
    AsSentWithoutCookies,
}

/// The clients of one key, each built when it is first asked for. They share the key's cookie
/// jar, so a session a plugin opened is the download's too.
#[derive(Clone, Default)]
struct Pooled {
    decoded: Option<Made>,
    as_sent: Option<Made>,
    without_cookies: Option<Made>,
}

/// A client and when it was made.
#[derive(Clone)]
struct Made {
    client: Client,
    jar: Arc<Jar>,
    at: Instant,
}

impl Pooled {
    fn slot(&mut self, encoding: BodyEncoding) -> &mut Option<Made> {
        match encoding {
            BodyEncoding::Decoded => &mut self.decoded,
            BodyEncoding::AsSent => &mut self.as_sent,
            BodyEncoding::AsSentWithoutCookies => &mut self.without_cookies,
        }
    }

    fn made(&self, encoding: BodyEncoding) -> Option<&Made> {
        match encoding {
            BodyEncoding::Decoded => self.decoded.as_ref(),
            BodyEncoding::AsSent => self.as_sent.as_ref(),
            BodyEncoding::AsSentWithoutCookies => self.without_cookies.as_ref(),
        }
    }
}

impl ClientKey {
    /// Whether the client belongs to one replay or one stranger's address rule rather than to
    /// an account, a proxy or a profile that comes back.
    fn is_scoped(&self) -> bool {
        self.replay_scope.is_some() || self.address_policy.is_some()
    }

    /// The key whose cookie jar this client shares: itself without the address rule. The rule
    /// decides which addresses a request may reach, never which session it belongs to.
    fn jar_key(&self) -> Self {
        Self {
            address_policy: None,
            ..self.clone()
        }
    }
}

impl ClientPool {
    /// Returns a matching cached client or creates one, for a plugin's or a resolver's
    /// requests: a compressed answer arrives decoded.
    pub async fn get_or_create(&self, context: ClientContext) -> Result<Client> {
        self.get_or_create_as(context, BodyEncoding::Decoded).await
    }

    /// The same for a transfer: a body arrives exactly as the server sent it, and no request
    /// asks for compression (RD-1560-04). The bytes of a range belong at the file's offsets;
    /// decoding them would write a different file.
    pub async fn get_or_create_transfer(&self, context: ClientContext) -> Result<Client> {
        self.get_or_create_as(context, BodyEncoding::AsSent).await
    }

    /// The same without cookies, for a provider that takes its account in the address
    /// (RD-1630-08): the ones of `context` are not sent, and none a server sets is kept.
    pub async fn get_or_create_transfer_without_cookies(
        &self,
        context: ClientContext,
    ) -> Result<Client> {
        self.get_or_create_as(context, BodyEncoding::AsSentWithoutCookies)
            .await
    }

    async fn get_or_create_as(
        &self,
        context: ClientContext,
        encoding: BodyEncoding,
    ) -> Result<Client> {
        Ok(self.shared(&context, encoding).await?.client)
    }

    async fn shared(&self, context: &ClientContext, encoding: BodyEncoding) -> Result<Made> {
        if let Some(made) = self
            .clients
            .read()
            .await
            .get(&context.key)
            .and_then(|pooled| pooled.made(encoding).cloned())
        {
            return Ok(made);
        }

        // The jar a client of the same session already has, or this context's own, which then
        // becomes that session's jar. Cookies imported into the context's jar (the vault's,
        // a profile's) are the same for every key with the same `jar_key`, since the key names
        // where they came from.
        let jar = Arc::clone(
            self.jars
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(context.key.jar_key())
                .or_insert_with(|| Arc::clone(&context.cookie_jar)),
        );
        let client = build_client(context, Arc::clone(&jar), encoding)?;
        let mut clients = self.clients.write().await;
        // Drop the account's previous client (stale cookies) instead of keeping it around.
        clients.retain(|key, _| {
            key.account_id != context.key.account_id
                || key.proxy_profile_id != context.key.proxy_profile_id
                || key.cookie_ref == context.key.cookie_ref
        });
        // Same for a profile that was edited: the old client still carries the previous
        // certificate and redirect scope, and would otherwise live until process exit.
        if let Some(profile_id) = context.key.auth_profile_id {
            clients.retain(|key, _| {
                key.auth_profile_id != Some(profile_id)
                    || key.auth_revision == context.key.auth_revision
            });
        }
        if context.key.is_scoped() {
            let mut scoped = self.scoped.lock().unwrap_or_else(PoisonError::into_inner);
            scoped.retain(|key| clients.contains_key(key));
            if !clients.contains_key(&context.key) {
                scoped.push_back(context.key.clone());
            }
            while scoped.len() > MAX_SCOPED_CLIENTS {
                if let Some(oldest) = scoped.pop_front() {
                    clients.remove(&oldest);
                }
            }
        }
        let made = clients
            .entry(context.key.clone())
            .or_default()
            .slot(encoding)
            .get_or_insert_with(|| Made {
                client,
                jar,
                at: Instant::now(),
            })
            .clone();
        // A jar outlives its last client by nothing: a changed cookie reference or an evicted
        // scope starts a session of its own, as a new client always did.
        self.jars
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|jar_key, _| clients.keys().any(|key| key.jar_key() == *jar_key));
        Ok(made)
    }

    /// A transfer's client and what it takes to replace it by one with new connections only
    /// (RD-1710-03). `with_cookies` as in [`Self::get_or_create_transfer`] and
    /// [`Self::get_or_create_transfer_without_cookies`].
    pub async fn transfer_client(
        &self,
        context: ClientContext,
        with_cookies: bool,
    ) -> Result<(Client, ClientRenewal)> {
        let encoding = if with_cookies {
            BodyEncoding::AsSent
        } else {
            BodyEncoding::AsSentWithoutCookies
        };
        let context = Arc::new(context);
        let made = self.shared(&context, encoding).await?;
        let renewal = ClientRenewal {
            pool: self.clone(),
            context,
            jar: made.jar,
            encoding,
        };
        Ok((made.client, renewal))
    }

    /// The pool's client of the transfer's key when it was made after `asked`, else a new one in
    /// its place. It goes on with the cookies of the transfer's own session: a pool cleared
    /// meanwhile, or a session begun since, does not have them, and is left as it is.
    pub(crate) async fn renewed(&self, renewal: &ClientRenewal, asked: Instant) -> Result<Client> {
        let mut clients = self.clients.write().await;
        let pooled = clients
            .get_mut(&renewal.context.key)
            .map(|pooled| pooled.slot(renewal.encoding))
            .filter(|slot| {
                slot.as_ref()
                    .is_some_and(|made| Arc::ptr_eq(&made.jar, &renewal.jar))
            });
        if let Some(Some(made)) = &pooled
            && made.at > asked
        {
            return Ok(made.client.clone());
        }
        let jar = Arc::clone(&renewal.jar);
        let client = build_client(&renewal.context, Arc::clone(&jar), renewal.encoding)?;
        if let Some(slot) = pooled {
            *slot = Some(Made {
                client: client.clone(),
                jar,
                at: Instant::now(),
            });
        }
        Ok(client)
    }

    /// Drops every cached connection, for example after global TLS changes.
    pub async fn clear(&self) {
        let mut clients = self.clients.write().await;
        clients.clear();
        self.jars
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.scoped
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

#[cfg(test)]
#[path = "client_pool_tests.rs"]
mod tests;
