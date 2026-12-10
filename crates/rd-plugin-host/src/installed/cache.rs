//! The verified manifests and locales of every installed package, kept between requests
//! (RD-1560-21).
//!
//! The remote-job form, the NZB hand-over and the interface's locale bundle each asked for them
//! per request, and every answer read every `component.wasm` back, hashed it and checked its
//! signature -- the digest covers the component, so nothing less proves a manifest. The
//! hand-over dialog alone sends three such requests at once. What they read only changes when
//! the installed set or the trust decision does, so the answer is kept and keyed by exactly
//! that:
//!
//! - the installer's own generation, raised by an install, a removal, a switch and a version
//!   choice ([`ContentsCache::invalidate`]);
//! - the verifier's generation, raised by every trust change -- a revoked key or digest is
//!   refused by the very next request, as it was without the cache;
//! - a stamp of the plugin folder: each member's path, length and modification time. Taken
//!   with `stat` alone, it opens no component, and it is what still catches a change no call
//!   in this process made -- a manifest edited in place stops counting, as before.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

use anyhow::Result;

use super::{VerifiedContents, disk::verified_contents_sync, disk::version_directories};
use crate::PluginInstaller;

/// The kept answer, shared by every clone of the installer.
#[derive(Clone, Default)]
pub(crate) struct ContentsCache {
    /// Raised by every change this process makes to the installed set or its choices.
    generation: Arc<AtomicU64>,
    /// Held across a pass, so requests that arrive together wait for one pass instead of each
    /// making their own.
    slot: Arc<tokio::sync::Mutex<Option<Cached>>>,
    /// How many `component.wasm` the passes read, for the tests that prove a request was
    /// answered without one.
    reads: Arc<AtomicU64>,
}

struct Cached {
    key: Key,
    contents: Arc<Vec<VerifiedContents>>,
}

/// What an answer is valid for; equal keys give equal answers.
#[derive(Eq, PartialEq)]
struct Key {
    installer: u64,
    verifier: u64,
    disk: Vec<Stamp>,
}

/// One file of an installed version as `stat` sees it; `None` when it is not there.
#[derive(Eq, PartialEq)]
struct Stamp {
    path: PathBuf,
    seen: Option<(u64, Option<SystemTime>)>,
}

impl ContentsCache {
    /// Drops the kept answer: the next request reads the plugin folder again.
    pub(crate) fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
}

impl PluginInstaller {
    /// Installed packages whose signature still covers what is on disk, without compiling them.
    ///
    /// The provider rows and the locale bundle are built from this rather than from
    /// `list_installed`: both hand a manifest's own claims to the running system — request
    /// domains, cookie scope, secret slots, the strings the interface shows — and a manifest
    /// edited on disk used to keep contributing all of it while the same package was refused
    /// the moment its component was loaded. Disabled plugins are still included; switching a
    /// plugin off is a user decision that each caller applies for itself.
    ///
    /// Answered from the kept pass while nothing it depends on changed (see the module).
    pub(super) async fn verified_contents(&self) -> Result<Arc<Vec<VerifiedContents>>> {
        let cache = &self.contents;
        let mut slot = cache.slot.lock().await;
        // Both generations before the folder is read: a change that lands during the pass
        // leaves the kept key behind it, and the next request reads again.
        let installer = cache.generation.load(Ordering::Acquire);
        let verifier = self.verifier.generation();
        let root = self.root.clone();
        let disk = tokio::task::spawn_blocking(move || stamps(&root)).await??;
        let key = Key {
            installer,
            verifier,
            disk,
        };
        if let Some(cached) = &*slot
            && cached.key == key
        {
            return Ok(Arc::clone(&cached.contents));
        }
        let root = self.root.clone();
        let verifier = self.verifier.clone();
        let choices = self.version_choices();
        let reported = self.reported.clone();
        let reads = Arc::clone(&cache.reads);
        let contents = Arc::new(
            tokio::task::spawn_blocking(move || {
                verified_contents_sync(&root, &verifier, &choices, &reported, &reads)
            })
            .await??,
        );
        *slot = Some(Cached {
            key,
            contents: Arc::clone(&contents),
        });
        Ok(contents)
    }

    /// How many `component.wasm` the verified-manifest passes of this installer read.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn verified_component_reads(&self) -> u64 {
        self.contents.reads.load(Ordering::Acquire)
    }
}

/// Every member of every installed version, in a stable order.
fn stamps(root: &Path) -> Result<Vec<Stamp>> {
    let mut versions = version_directories(root)?;
    versions.sort();
    let mut stamps = Vec::new();
    for version in versions {
        for member in [
            crate::MANIFEST_MEMBER,
            crate::COMPONENT_MEMBER,
            crate::SIGNATURE_MEMBER,
        ] {
            stamps.push(stamp(version.join(member)));
        }
        let locales = version.join("locales");
        let mut files: Vec<PathBuf> = std::fs::read_dir(&locales)
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        stamps.push(stamp(locales));
        stamps.extend(files.into_iter().map(stamp));
    }
    Ok(stamps)
}

fn stamp(path: PathBuf) -> Stamp {
    let seen = std::fs::metadata(&path)
        .ok()
        .map(|metadata| (metadata.len(), metadata.modified().ok()));
    Stamp { path, seen }
}

#[cfg(test)]
#[path = "cache_tests.rs"]
mod tests;
