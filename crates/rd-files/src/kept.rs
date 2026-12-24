//! The note beside a partial file about progress that only a broken connection left
//! (RD-1650-18).
//!
//! A transfer that breaks records what arrived, so the next attempt goes on from there. Such
//! progress is a gift: where the next attempt cannot continue it, or nothing proves that the source
//! still has the same file, it starts over. Progress of an ordinary checkpoint is not given up
//! without asking, so the two have to be told apart, also after a restart. `<id>.kept` says for each key, a chunk's id or the download's, up to which
//! byte the progress is only kept. More than that on record is ordinary progress.
//!
//! It is written before the progress it speaks about, so a stop in between leaves a note about
//! bytes no row counts, which says nothing.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result};

/// How long a replaced note may still be held by another program on Windows.
const RELEASE_WAIT: Duration = Duration::from_secs(2);

fn note_of(part_path: &Path) -> PathBuf {
    part_path.with_extension("kept")
}

/// The note beside `part_path`, and what a stop while it was replaced leaves. Both go wherever
/// the partial file goes.
#[must_use]
pub fn kept_notes(part_path: &Path) -> [PathBuf; 2] {
    [note_of(part_path), part_path.with_extension("kept.tmp")]
}

/// Up to which byte the progress of `key` is only kept; 0 when nothing says so. Of a note that
/// cannot be read, everything is: it was written about something.
pub async fn kept_up_to(part_path: &Path, key: &str) -> u64 {
    let note = match tokio::fs::read_to_string(note_of(part_path)).await {
        Ok(note) => note,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return 0,
        Err(_) => return u64::MAX,
    };
    entries(&note)
        .find_map(|(name, up_to)| (name == key).then_some(up_to))
        .unwrap_or_default()
}

/// Whether any of the bytes in `part_path` were left by a broken connection.
pub async fn any_kept(part_path: &Path) -> bool {
    match tokio::fs::read_to_string(note_of(part_path)).await {
        Ok(note) => entries(&note).any(|(_, up_to)| up_to > 0),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

/// Notes that the progress of `key` up to `up_to` is only kept, and makes the note durable. 0
/// takes back what was noted.
///
/// # Errors
///
/// When the note cannot be written. The progress must not be recorded then.
pub async fn note_kept(part_path: &Path, key: &str, up_to: u64) -> Result<()> {
    let path = note_of(part_path);
    let key = key.to_owned();
    tokio::task::spawn_blocking(move || {
        let old = match std::fs::read_to_string(&path) {
            Ok(old) => old,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            // What it says about the other keys must not be lost.
            Err(error) => return Err(error.into()),
        };
        let mut note: String = entries(&old)
            .filter(|(name, _)| *name != key)
            .map(|(name, up_to)| format!("{name} {up_to}\n"))
            .collect();
        note.push_str(&format!("{key} {up_to}\n"));
        crate::durable::write_atomically(&path, note.as_bytes(), RELEASE_WAIT)
    })
    .await?
    .context("note what a broken connection left")
}

/// Removes the note; one that stays is only logged.
pub async fn discard_kept(part_path: &Path) {
    for path in kept_notes(part_path) {
        if let Err(error) = tokio::fs::remove_file(&path).await
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(path = %path.display(), %error, "a partial file's note was not discarded");
        }
    }
}

fn entries(note: &str) -> impl Iterator<Item = (&str, u64)> {
    note.lines().filter_map(|line| {
        let (name, up_to) = line.split_once(' ')?;
        Some((name, up_to.parse().ok()?))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn every_key_has_its_own_entry_until_the_note_goes() {
        let directory = tempfile::tempdir().expect("tempdir");
        let part = directory.path().join("file.part");
        assert_eq!(kept_up_to(&part, "a").await, 0);
        note_kept(&part, "a", 10).await.expect("first");
        note_kept(&part, "b", 20).await.expect("second");
        note_kept(&part, "a", 30).await.expect("again");
        assert_eq!(kept_up_to(&part, "a").await, 30);
        assert_eq!(kept_up_to(&part, "b").await, 20);
        note_kept(&part, "a", 0).await.expect("taken back");
        assert_eq!(kept_up_to(&part, "a").await, 0);
        assert!(any_kept(&part).await);
        note_kept(&part, "b", 0).await.expect("taken back");
        assert!(!any_kept(&part).await);
        std::fs::write(&kept_notes(&part)[1], b"half").expect("a half written note");
        discard_kept(&part).await;
        assert!(kept_notes(&part).iter().all(|note| !note.exists()));
    }

    /// Its bytes are not text, as after a power cut.
    #[tokio::test]
    async fn a_note_that_cannot_be_read_counts_for_everything() {
        let directory = tempfile::tempdir().expect("tempdir");
        let part = directory.path().join("file.part");
        std::fs::write(note_of(&part), [0xff, 0xfe]).expect("note");
        assert_eq!(kept_up_to(&part, "a").await, u64::MAX);
        assert!(any_kept(&part).await);
        assert!(note_kept(&part, "a", 10).await.is_err());
    }
}
