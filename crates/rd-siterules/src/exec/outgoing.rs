//! What one request of a run sends, what makes two of them the same, and what a redirect turns
//! one into (RD-1680-05).

use std::{
    collections::BTreeMap,
    hash::{DefaultHasher, Hash, Hasher},
};

use url::Url;

use super::{error::RunError, ports::Method};

/// One request, before the run's checks.
pub(super) struct Outgoing {
    pub(super) url: Url,
    pub(super) method: Method,
    /// Form fields; empty for a `GET`.
    pub(super) form: BTreeMap<String, String>,
    /// Send the fields as one JSON object (RD-1170-03).
    pub(super) json: bool,
    /// The form whose redirect led here, by its digest. A page is worth reading again after a
    /// form: the form may have changed what it says.
    after: Option<u64>,
}

impl Outgoing {
    pub(super) fn new(
        url: Url,
        method: Method,
        form: BTreeMap<String, String>,
        json: bool,
    ) -> Self {
        Self {
            url,
            method,
            form,
            json,
            after: None,
        }
    }

    /// What the cycle set remembers: the address and a digest of the rest, so that no fields
    /// are held for it. The fragment never reaches the server, so two addresses that differ
    /// only in it are one request.
    pub(super) fn key(&self) -> (String, u64) {
        let mut url = self.url.clone();
        url.set_fragment(None);
        let mut hasher = DefaultHasher::new();
        self.method.as_str().hash(&mut hasher);
        self.form.hash(&mut hasher);
        self.json.hash(&mut hasher);
        self.after.hash(&mut hasher);
        (url.into(), hasher.finish())
    }

    /// The request a redirect with `status` to `target` asks for. The run's own checks apply to
    /// it as to every other.
    ///
    /// 307 and 308 keep the method and the fields, though never from https to http. After any
    /// other redirect a form becomes a `GET` without fields, as every browser does it.
    pub(super) fn redirected(self, status: u16, target: Url) -> Result<Self, RunError> {
        if self.method == Method::Get {
            return Ok(Self {
                url: target,
                ..self
            });
        }
        if matches!(status, 307 | 308) {
            if self.url.scheme() == "https" && target.scheme() != "https" {
                return Err(RunError::TargetNotAllowed {
                    url: target.to_string(),
                });
            }
            return Ok(Self {
                url: target,
                ..self
            });
        }
        let mut hasher = DefaultHasher::new();
        self.key().hash(&mut hasher);
        Ok(Self {
            after: Some(hasher.finish()),
            ..Self::new(target, Method::Get, BTreeMap::new(), false)
        })
    }
}
