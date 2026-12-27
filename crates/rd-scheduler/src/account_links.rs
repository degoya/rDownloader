//! The link a file got and could not use, kept for its next attempt (RD-1600-09).
//!
//! A premium hoster makes a link for every form it is sent, and one that bills by the link
//! counts each one as the whole file. A file whose link met its account's connection limit —
//! refused at the probe, or every chunk refused — never used it; it waits for a free
//! connection, and its next attempt takes the same link instead of sending the form again.
//!
//! Kept in memory only, never in the database, an event or a log: the link is a signed
//! address. Not kept past [`KEPT_FOR`], after which a hoster may no longer honour it; a link it
//! refuses anyway fails like any other and the next attempt resolves afresh.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use rd_core::DownloadId;
use rd_plugin_api::ResolvedDownload;

/// How long a kept link is taken up again.
const KEPT_FOR: Duration = Duration::from_secs(10 * 60);

struct Link {
    resolved: ResolvedDownload,
    made: Instant,
    /// Set when the file waits for a connection with it; else it goes when the attempt ends.
    kept: bool,
}

/// The links of the attempts in flight and of the files waiting with theirs; cheap to clone.
#[derive(Clone, Default)]
pub(crate) struct AccountLinks {
    links: Arc<Mutex<HashMap<DownloadId, Link>>>,
}

impl std::fmt::Debug for AccountLinks {
    // No address, not even in a debug print.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AccountLinks")
            .finish_non_exhaustive()
    }
}

impl AccountLinks {
    fn with<T>(&self, apply: impl FnOnce(&mut HashMap<DownloadId, Link>) -> T) -> T {
        apply(&mut self.links.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The attempt of `download` resolved `resolved`.
    pub(crate) fn made(&self, download: DownloadId, resolved: &ResolvedDownload) {
        self.with(|links| {
            links.insert(
                download,
                Link {
                    resolved: resolved.clone(),
                    made: Instant::now(),
                    kept: false,
                },
            );
        });
    }

    /// `download` waits for a connection with the link its attempt made.
    pub(crate) fn keep(&self, download: DownloadId) {
        self.with(|links| {
            if let Some(link) = links.get_mut(&download) {
                link.kept = true;
            }
        });
    }

    /// The attempt of `download` ended; its link goes unless the file waits with it.
    pub(crate) fn ended(&self, download: DownloadId) {
        self.with(|links| {
            if links.get(&download).is_some_and(|link| !link.kept) {
                links.remove(&download);
            }
        });
    }

    /// The link `download` kept, while a hoster still honours it; taken once, unless this
    /// attempt keeps it again, and never older for it than it is.
    pub(crate) fn take(&self, download: DownloadId) -> Option<ResolvedDownload> {
        self.with(|links| {
            let link = links.get_mut(&download)?;
            let usable = std::mem::take(&mut link.kept) && link.made.elapsed() < KEPT_FOR;
            if !usable {
                links.remove(&download);
                return None;
            }
            Some(link.resolved.clone())
        })
    }
}

#[cfg(test)]
#[path = "account_links_tests.rs"]
mod tests;
