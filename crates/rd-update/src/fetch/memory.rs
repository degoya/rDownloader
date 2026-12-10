//! The in-memory [`Fetcher`] tests serve manifests and artifacts from; built only for tests and
//! the `test-support` feature (RD-1560-33).

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use futures_util::stream::{self, StreamExt};

use super::{Download, Fetcher};

/// A fetcher that serves fixed bodies from memory and records what was asked of it.
///
/// For tests here and in the service's API tests; an address it does not hold answers `404`.
#[derive(Clone, Default)]
pub struct MemoryFetcher {
    bodies: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl MemoryFetcher {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Serves `body` at `url` from now on.
    pub fn serve(&self, url: &str, body: impl Into<Vec<u8>>) {
        if let Ok(mut bodies) = self.bodies.lock() {
            bodies.insert(url.to_owned(), body.into());
        }
    }

    /// Every address asked for so far, in order.
    #[must_use]
    pub fn requests(&self) -> Vec<String> {
        self.requests
            .lock()
            .map(|requests| requests.clone())
            .unwrap_or_default()
    }

    fn body(&self, url: &url::Url) -> Option<Vec<u8>> {
        if let Ok(mut requests) = self.requests.lock() {
            requests.push(url.to_string());
        }
        self.bodies.lock().ok()?.get(url.as_str()).cloned()
    }
}

#[async_trait::async_trait]
impl Fetcher for MemoryFetcher {
    async fn fetch(&self, url: &url::Url, limit: u64) -> Result<Option<Vec<u8>>> {
        let Some(body) = self.body(url) else {
            return Ok(None);
        };
        ensure!(
            u64::try_from(body.len()).unwrap_or(u64::MAX) <= limit,
            "{url} is larger than {limit} bytes"
        );
        Ok(Some(body))
    }

    async fn open(&self, url: &url::Url) -> Result<Download> {
        let body = self
            .body(url)
            .with_context(|| format!("{url} answered 404 Not Found"))?;
        let length = u64::try_from(body.len()).ok();
        // Several chunks, as a network delivers them, so the streaming path is what is tested.
        let chunks: Vec<Result<Bytes>> = body
            .chunks(7)
            .map(|chunk| Ok(Bytes::copy_from_slice(chunk)))
            .collect();
        Ok(Download {
            length,
            chunks: stream::iter(chunks).boxed(),
        })
    }
}
