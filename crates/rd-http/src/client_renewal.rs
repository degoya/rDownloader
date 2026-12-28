//! A client whose connections are all new, in place of one a transfer runs on (RD-1710-03).
//!
//! Asking the same client again would go over the same connection: over HTTP/2 always, over
//! HTTP/1.1 often. The pool therefore gives up its client of the key and builds another with the
//! same proxy, certificates, address rule and cookie jar. The old one closes its connections once
//! the last transfer that holds it has ended.

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};

use anyhow::Result;
use reqwest::{Client, cookie::Jar};

use crate::client_pool::{BodyEncoding, ClientContext, ClientPool};

/// What a transfer needs to get such a client.
#[derive(Clone)]
pub struct ClientRenewal {
    pub(crate) pool: ClientPool,
    pub(crate) context: Arc<ClientContext>,
    /// The cookies the running client uses.
    pub(crate) jar: Arc<Jar>,
    pub(crate) encoding: BodyEncoding,
}

impl std::fmt::Debug for ClientRenewal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ClientRenewal")
    }
}

/// The client all connections of one file are opened with.
#[derive(Clone, Debug, Default)]
pub struct TransferClient {
    current: Arc<Mutex<Client>>,
    renewal: Option<ClientRenewal>,
}

impl From<Client> for TransferClient {
    fn from(client: Client) -> Self {
        Self::new(client, None)
    }
}

impl TransferClient {
    /// Without `renewal` its connections cannot be replaced.
    #[must_use]
    pub fn new(client: Client, renewal: Option<ClientRenewal>) -> Self {
        Self {
            current: Arc::new(Mutex::new(client)),
            renewal,
        }
    }

    #[must_use]
    pub fn current(&self) -> Client {
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) const fn is_renewable(&self) -> bool {
        self.renewal.is_some()
    }

    /// Goes on with a client made after `asked`; one another transfer had made since is taken.
    pub(crate) async fn renew(&self, asked: Instant) -> Result<()> {
        let Some(renewal) = &self.renewal else {
            return Ok(());
        };
        let client = renewal.pool.renewed(renewal, asked).await?;
        *self.current.lock().unwrap_or_else(PoisonError::into_inner) = client;
        Ok(())
    }
}
