//! Walking an archive's members, whoever wrote it (RD-1720-06).
//!
//! The `tar` crate reads an extension header -- a long name, a PAX record -- into memory whole
//! before anybody sees the member it belongs to. A backup only ever has the long names the writer
//! needs past a hundred characters, so the walk is over the raw headers: a long name is read up to
//! [`MAX_NAME_BYTES`], and every other kind of member is refused before a byte of it is read.

use std::collections::BTreeMap;
use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use anyhow::{Context, Result};
use tar::{Entries, Entry, EntryType};

use crate::manifest::{MANIFEST_NAME, MAX_MANIFEST_BYTES, Manifest, ManifestPart};

/// The longest member name an archive may carry.
const MAX_NAME_BYTES: u64 = 16 << 10;

/// The next member with its name, or nothing at the archive's end.
pub(crate) fn next<'a, R: Read>(
    entries: &mut Entries<'a, R>,
) -> Result<Option<(String, Entry<'a, R>)>> {
    let mut long = None;
    loop {
        let Some(entry) = entries.next() else {
            anyhow::ensure!(long.is_none(), "the archive ends after a long name");
            return Ok(None);
        };
        let mut entry = entry.context("read an archive member")?;
        if entry.header().entry_type() == EntryType::GNULongName {
            anyhow::ensure!(
                long.is_none() && entry.size() <= MAX_NAME_BYTES,
                "an archive member has too long a name"
            );
            let mut name = Vec::new();
            entry.read_to_end(&mut name)?;
            if name.last() == Some(&0) {
                name.pop();
            }
            long = Some(String::from_utf8(name).context("an archive member name is not UTF-8")?);
            continue;
        }
        let name = match long.take() {
            Some(name) => name,
            None => entry
                .path()?
                .to_str()
                .map(str::to_owned)
                .context("an archive member name is not UTF-8")?,
        };
        anyhow::ensure!(
            entry.header().entry_type() == EntryType::Regular,
            "archive member {name} is not a plain file"
        );
        return Ok(Some((name, entry)));
    }
}

/// The manifest, which every archive starts with, checked.
pub(crate) fn manifest<R: Read>(entries: &mut Entries<'_, R>) -> Result<Manifest> {
    let (name, mut first) = next(entries)?.context("the archive is empty")?;
    anyhow::ensure!(
        name == MANIFEST_NAME,
        "the archive does not start with its manifest"
    );
    anyhow::ensure!(
        first.size() <= MAX_MANIFEST_BYTES,
        "the manifest is too large"
    );
    let mut bytes = Vec::new();
    first.read_to_end(&mut bytes)?;
    let manifest: Manifest = serde_json::from_slice(&bytes).context("parse the manifest")?;
    manifest.check()?;
    Ok(manifest)
}

/// The parts still to come, by name; a manifest may hold a hundred thousand of them.
pub(crate) fn expected(manifest: &Manifest) -> BTreeMap<&str, &ManifestPart> {
    manifest
        .parts
        .iter()
        .map(|part| (part.name.as_str(), part))
        .collect()
}

/// Reading stopped before the archive's end, by its [`ReadLimit`].
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("reading the archive took too long or was called off")]
pub(crate) struct Stopped;

/// Until when an archive may be read, and whether somebody still waits for it. The reading runs on
/// a thread nobody can cancel, so it asks.
#[derive(Clone, Debug, Default)]
pub struct ReadLimit {
    until: Option<Instant>,
    called_off: Arc<AtomicBool>,
}

impl ReadLimit {
    #[must_use]
    pub fn until(deadline: Instant) -> Self {
        Self {
            until: Some(deadline),
            called_off: Arc::default(),
        }
    }

    /// Calls the reading off once dropped.
    #[must_use]
    pub fn while_wanted(&self) -> Wanted {
        Wanted(Arc::clone(&self.called_off))
    }

    pub(crate) fn check(&self) -> Result<()> {
        let over = self.until.is_some_and(|until| Instant::now() >= until);
        if over || self.called_off.load(Ordering::Relaxed) {
            return Err(Stopped.into());
        }
        Ok(())
    }
}

/// Reads what follows the last member up to the end of the sealed stream, which is what opens its
/// final chunk: a cut or an appended tail cannot hide behind the tar stream's end mark.
pub(crate) fn to_the_end(stream: &mut impl std::io::Read, limit: &ReadLimit) -> Result<()> {
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        limit.check()?;
        if stream
            .read(&mut buffer)
            .context("read the archive to its end")?
            == 0
        {
            return Ok(());
        }
    }
}

/// Held by whoever waits for a reading; see [`ReadLimit::while_wanted`].
#[derive(Debug)]
pub struct Wanted(Arc<AtomicBool>);

impl Drop for Wanted {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
#[path = "members_tests.rs"]
mod tests;
