//! Opening an archive for a restore (RD-160-03): the key from the passphrase, the check that it
//! opens the archive at all, the read-only pass a preview makes, and the unpack a test restore
//! and a restore start from.
//!
//! The key always comes from the passphrase the person types and the salt in the archive's
//! header, never from the key the service keeps for its scheduled runs (owner's decision,
//! 2026-09-28): a restore proves that somebody knows the passphrase, not that they hold a
//! session.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

use super::RestoreError;
use crate::archive;
use crate::crypto::BackupKey;
use crate::manifest::{Manifest, ManifestPart, ManifestRefusal, is_safe_member_name};
use crate::members::{self, Stopped};
use crate::stream::{self, OpeningReader};

/// The largest part a preview keeps in memory; the settings bundle and the two JSON lists are
/// far below it, and anything bigger is only hashed.
pub(crate) const MAX_KEPT_PART_BYTES: u64 = 64 << 20;
/// The most a preview keeps of all parts together.
const MAX_KEPT_BYTES: u64 = 256 << 20;

pub use crate::members::{ReadLimit, Wanted};

/// Derives the archive's key from `passphrase` and checks that it opens the first chunk.
///
/// # Errors
///
/// `backup.restore_not_archive` when the file is no archive of this build,
/// `backup.restore_passphrase_wrong` when the key does not open it — a damaged first chunk
/// looks the same, which the message says.
pub async fn key_for(archive: &Path, passphrase: &str) -> Result<BackupKey, RestoreError> {
    let header = {
        let archive = archive.to_path_buf();
        tokio::task::spawn_blocking(move || stream::read_header(&archive))
            .await
            .map_err(|error| RestoreError::new("backup.restore_failed", error))?
            .map_err(|error| RestoreError::new("backup.restore_not_archive", error))?
    };
    let key = BackupKey::derive(passphrase, header.salt)
        .await
        .map_err(|error| RestoreError::new("backup.restore_failed", error))?;
    let archive = archive.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let file = File::open(&archive)?;
        let mut reader = OpeningReader::new(file, &key)?;
        let mut first = [0_u8; 1];
        reader.read_exact(&mut first)?;
        Ok::<_, std::io::Error>(key)
    })
    .await
    .map_err(|error| RestoreError::new("backup.restore_failed", error))?
    .map_err(|error| RestoreError::new("backup.restore_passphrase_wrong", error))
}

/// What a read-only pass over an archive found: the manifest, and the parts it kept.
#[derive(Debug)]
pub struct ArchiveContents {
    pub manifest: Manifest,
    /// The parts `keep` asked for, by member name.
    pub kept: BTreeMap<String, Vec<u8>>,
}

/// Reads the whole archive without writing anything: every member is checked against the
/// manifest exactly as [`archive::extract_archive`] checks it, and the parts `keep` names are
/// held in memory. What a preview is built from — it changes no state.
///
/// # Errors
///
/// `backup.restore_damaged` when a member is unknown, missing, doubled or does not match,
/// `backup.restore_format_newer` and `backup.restore_scripts_too_large` when the manifest is refused.
pub async fn read_archive(
    archive: &Path,
    key: BackupKey,
    keep: fn(&ManifestPart) -> bool,
) -> Result<ArchiveContents, RestoreError> {
    read_archive_within(archive, key, keep, ReadLimit::default()).await
}

/// [`read_archive`] that ends at its limit.
///
/// # Errors
///
/// As [`read_archive`], and `backup.setup_too_slow` past the limit.
pub async fn read_archive_within(
    archive: &Path,
    key: BackupKey,
    keep: fn(&ManifestPart) -> bool,
    limit: ReadLimit,
) -> Result<ArchiveContents, RestoreError> {
    let archive = archive.to_path_buf();
    tokio::task::spawn_blocking(move || read_blocking(&archive, &key, keep, &limit))
        .await
        .map_err(|error| RestoreError::new("backup.restore_failed", error))?
        .map_err(|error| refused(&error))
}

/// The refusal of an archive: a manifest's own code, damage otherwise.
fn refused(error: &anyhow::Error) -> RestoreError {
    if error.downcast_ref::<Stopped>().is_some() {
        return RestoreError::new("backup.setup_too_slow", error);
    }
    let code = error
        .downcast_ref::<ManifestRefusal>()
        .map_or("backup.restore_damaged", |refusal| refusal.code());
    RestoreError::new(code, format!("{error:#}"))
}

/// Whether a part is held in memory: `keep` asks for it and its manifest entry is within
/// [`MAX_KEPT_PART_BYTES`]. The read stops a member at its stated size, so the entry is the
/// bound.
fn keeps(part: &ManifestPart, keep: fn(&ManifestPart) -> bool) -> bool {
    keep(part) && part.size <= MAX_KEPT_PART_BYTES
}

fn read_blocking(
    archive: &Path,
    key: &BackupKey,
    keep: fn(&ManifestPart) -> bool,
    limit: &ReadLimit,
) -> anyhow::Result<ArchiveContents> {
    let reader = OpeningReader::new(File::open(archive)?, key)?;
    let mut tar = tar::Archive::new(reader);
    let mut entries = tar.entries()?.raw(true);
    let manifest = members::manifest(&mut entries)?;
    let mut expected = members::expected(&manifest);

    let mut kept = BTreeMap::new();
    let mut kept_bytes = 0_u64;
    let mut buffer = vec![0_u8; 64 * 1024];
    while let Some((name, mut entry)) = members::next(&mut entries)? {
        let part = expected
            .remove(name.as_str())
            .filter(|_| is_safe_member_name(&name))
            .ok_or_else(|| {
                anyhow::anyhow!("archive member {name} is not in the manifest, or there twice")
            })?;
        let keeping = keeps(part, keep);
        if keeping {
            kept_bytes = kept_bytes.saturating_add(part.size);
            anyhow::ensure!(
                kept_bytes <= MAX_KEPT_BYTES,
                "the archive's lists are larger than a backup's ever are"
            );
        }
        let mut held = Vec::new();
        let mut hasher = Sha256::new();
        let mut size = 0_u64;
        loop {
            limit.check()?;
            let count = entry.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
            size += count as u64;
            anyhow::ensure!(
                size <= part.size,
                "archive member {name} is longer than stated"
            );
            if keeping {
                held.extend_from_slice(&buffer[..count]);
            }
        }
        anyhow::ensure!(
            size == part.size && hex::encode(hasher.finalize()) == part.sha256,
            "archive member {name} does not match its manifest entry"
        );
        if keeping {
            kept.insert(name, held);
        }
    }
    if let Some(missing) = expected.keys().next() {
        anyhow::bail!("archive member {missing} is missing");
    }
    members::to_the_end(&mut tar.into_inner(), limit)?;
    Ok(ArchiveContents { manifest, kept })
}

/// Unpacks and checks the whole archive into `into`, a folder that must not exist yet.
///
/// The thread that unpacks removes the folder when it does not finish. It also stops once nobody
/// waits for it any more, so nothing is written after whoever asked has cleaned up.
///
/// # Errors
///
/// `backup.restore_damaged` when the archive does not match its manifest, `backup.setup_too_slow`
/// past the limit.
pub async fn unpack(
    archive: &Path,
    key: BackupKey,
    into: &Path,
    limit: ReadLimit,
) -> Result<Manifest, RestoreError> {
    let _wanted = limit.while_wanted();
    let archive = archive.to_path_buf();
    let into = into.to_path_buf();
    tokio::task::spawn_blocking(move || -> anyhow::Result<Manifest> {
        std::fs::create_dir(&into)?;
        // The unpacked database is a plain copy; the owner's alone (RD-1190-22).
        let unpacked = rd_files::restrict_to_owner(&into)
            .map_err(anyhow::Error::from)
            .and_then(|()| archive::extract_archive_within(&archive, &key, &into, &limit));
        if unpacked.is_err()
            && let Err(error) = std::fs::remove_dir_all(&into)
        {
            tracing::warn!(%error, "an unfinished restore folder could not be removed");
        }
        unpacked
    })
    .await
    .map_err(|error| RestoreError::new("backup.restore_failed", error))?
    .map_err(|error| refused(&error))
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::crypto::{KEY_LEN, SALT_LEN};
    use crate::manifest::{MANIFEST_NAME, MAX_MANIFEST_BYTES, PartKind};
    use crate::stream::SealingWriter;

    fn key() -> BackupKey {
        BackupKey::from_stored(&[7; KEY_LEN], &[3; SALT_LEN]).expect("key")
    }

    /// A sealed archive whose manifest header states `stated` bytes, of which none follow: the
    /// limit is checked on the header, before a byte is read.
    fn manifest_stating(path: &Path, stated: u64) {
        let mut header = tar::Header::new_gnu();
        header.set_path(MANIFEST_NAME).expect("name");
        header.set_size(stated);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_mode(0o600);
        header.set_cksum();
        let file = File::create(path).expect("create");
        let mut writer = SealingWriter::new(file, &key()).expect("seal");
        writer.write_all(header.as_bytes()).expect("header");
        writer.write_all(&[0; 1024]).expect("end of archive");
        writer.finish().expect("finish");
    }

    #[tokio::test]
    async fn a_manifest_stated_past_its_limit_is_refused_before_it_is_read() {
        let directory = tempfile::tempdir().expect("temp");
        for (stated, refused) in [(MAX_MANIFEST_BYTES, false), (MAX_MANIFEST_BYTES + 1, true)] {
            let path = directory.path().join(format!("{stated}.rdbackup"));
            manifest_stating(&path, stated);
            let read = read_archive(&path, key(), |_| false)
                .await
                .expect_err("no manifest to read");
            let verified = archive::verify_archive(&path, &key()).expect_err("nor to verify");
            for detail in [read.detail, format!("{verified:#}")] {
                assert_eq!(
                    detail.contains("the manifest is too large"),
                    refused,
                    "{stated}: {detail}"
                );
            }
        }
    }

    #[test]
    fn a_part_past_the_kept_limit_is_only_hashed() {
        let part = |size| ManifestPart {
            name: "settings.json".to_owned(),
            kind: PartKind::Settings,
            size,
            sha256: String::new(),
        };
        assert!(keeps(&part(MAX_KEPT_PART_BYTES), |_| true));
        assert!(!keeps(&part(MAX_KEPT_PART_BYTES + 1), |_| true));
        assert!(
            !keeps(&part(1), |_| false),
            "what is not asked for is not kept"
        );
    }
}
