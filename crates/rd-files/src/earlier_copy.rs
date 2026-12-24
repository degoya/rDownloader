//! Whether what lies at the target of a move is the copy an earlier pass of it left (RD-1660-10).
//!
//! A pass that stops between giving a copy its name and removing the original leaves both. The next
//! one takes the copy for its own only when nothing tells the two apart: every byte of every file,
//! and in a folder the same names all the way down. What it answers is then released like a copy
//! just made, so a file that changes meanwhile stays. Any doubt leaves both.

use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs::{self, File},
    io::{ErrorKind, Read as _, Result},
    path::{Path, PathBuf},
};

use crate::{
    PlacedCopy, VerifiedMoveError, durable,
    originals::{Originals, Stamp},
    same_place,
    verified_move::failed,
};

const BUFFER_BYTES: usize = 1024 * 1024;

/// The file or folder at `copy` as the copy of `from` that a stop left; `None` when anything about
/// it differs, or when the two share a place by another path. A copy holds no links, so neither a
/// link nor a folder with one is any.
///
/// # Errors
///
/// When one of the two cannot be read.
pub async fn earlier_copy(
    from: &Path,
    copy: &Path,
) -> std::result::Result<Option<PlacedCopy>, VerifiedMoveError> {
    let (source, target) = (from.to_path_buf(), copy.to_path_buf());
    tokio::task::spawn_blocking(move || compare(&source, &target))
        .await
        .unwrap_or_else(|error| Err(std::io::Error::other(error)))
        .map_err(|error| failed(from, copy, error))
}

fn compare(from: &Path, copy: &Path) -> Result<Option<PlacedCopy>> {
    let Some(pairs) = Pairs::of(from, copy)? else {
        return Ok(None);
    };
    // Before anything is read: one inside the other, or one folder at any level, is no copy.
    if same_place::holds(from, copy)? || same_place::holds(copy, from)? {
        return Ok(None);
    }
    for (one, other) in &pairs.folders {
        if same_place::share_a_place(one, other)? {
            return Ok(None);
        }
    }
    if same_place::same_entry(from, copy)? {
        return Ok(None);
    }
    let mut size_bytes = 0;
    let mut originals = Originals::default();
    for (folder, _) in &pairs.folders {
        originals.add_folder(folder);
    }
    for (one, other) in &pairs.files {
        let (stamp, there) = (stamp_of(one)?, stamp_of(other)?);
        if same_place::same_numbers(one, other)? || !same_bytes(one, other)? {
            return Ok(None);
        }
        // Somebody wrote to one of them while they were compared.
        if stamp_of(one)? != stamp || stamp_of(other)? != there {
            return Ok(None);
        }
        size_bytes += fs::metadata(one)?.len();
        originals.add_file(one, stamp);
    }
    for (_, folder) in &pairs.folders {
        durable::sync_directory(folder);
    }
    durable::sync_directory(same_place::folder_of(copy));
    Ok(Some(PlacedCopy {
        size_bytes,
        digest: None,
        source_remains: true,
        originals,
    }))
}

fn stamp_of(path: &Path) -> Result<Stamp> {
    Ok(Stamp::of(&fs::metadata(path)?))
}

/// The files and folders of an original beside those of what may be its copy.
#[derive(Default)]
struct Pairs {
    files: Vec<(PathBuf, PathBuf)>,
    /// A folder comes before the ones in it.
    folders: Vec<(PathBuf, PathBuf)>,
}

impl Pairs {
    /// `None` when the names, the kinds or the sizes differ already.
    fn of(from: &Path, copy: &Path) -> Result<Option<Self>> {
        let mut pairs = Self::default();
        let mut pending = vec![(from.to_path_buf(), copy.to_path_buf())];
        while let Some((one, other)) = pending.pop() {
            let there = fs::symlink_metadata(&other)?;
            if fs::symlink_metadata(&one)?.is_dir() {
                if !there.is_dir() {
                    return Ok(None);
                }
                let names = names_in(&one)?;
                if names != names_in(&other)? {
                    return Ok(None);
                }
                pending.extend(names.iter().map(|name| (one.join(name), other.join(name))));
                pairs.folders.push((one, other));
                continue;
            }
            // A link to a file was copied as the file it leads to.
            let same = match fs::metadata(&one) {
                Ok(file) => file.is_file() && there.is_file() && file.len() == there.len(),
                Err(error) if error.kind() == ErrorKind::NotFound => false,
                Err(error) => return Err(error),
            };
            if !same {
                return Ok(None);
            }
            pairs.files.push((one, other));
        }
        Ok(Some(pairs))
    }
}

fn names_in(folder: &Path) -> Result<BTreeSet<OsString>> {
    fs::read_dir(folder)?
        .map(|entry| Ok(entry?.file_name()))
        .collect()
}

fn same_bytes(one: &Path, other: &Path) -> Result<bool> {
    let (mut one, mut other) = (File::open(one)?, File::open(other)?);
    let (mut first, mut second) = (Vec::new(), Vec::new());
    loop {
        first.clear();
        second.clear();
        one.by_ref()
            .take(BUFFER_BYTES as u64)
            .read_to_end(&mut first)?;
        other
            .by_ref()
            .take(BUFFER_BYTES as u64)
            .read_to_end(&mut second)?;
        if first != second {
            return Ok(false);
        }
        if first.is_empty() {
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::earlier_copy;
    use crate::release_source;

    fn write(path: &Path, content: &str) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(path, content).expect("write");
    }

    /// `Extras` with a file, a folder with a file, and an empty folder.
    fn extras(folder: &Path) {
        write(&folder.join("a.txt"), "one");
        write(&folder.join("sub").join("b.txt"), "two");
        std::fs::create_dir(folder.join("empty")).expect("folder");
    }

    async fn is_copy(from: &Path, copy: &Path) -> bool {
        earlier_copy(from, copy).await.expect("read").is_some()
    }

    #[tokio::test]
    async fn a_whole_copy_is_one_and_only_the_original_goes() {
        let directory = tempfile::tempdir().expect("tempdir");
        let (from, copy) = (directory.path().join("from"), directory.path().join("copy"));
        extras(&from);
        extras(&copy);
        let placed = earlier_copy(&from, &copy).await.expect("read");
        let placed = placed.expect("a copy");
        assert_eq!(placed.size_bytes, 6);
        // Written to after the comparison: that file stays, with the folder it is in.
        write(&from.join("sub").join("b.txt"), "more");
        release_source(&from, &placed).await.expect_err("one stays");
        assert!(!from.join("a.txt").exists() && !from.join("empty").exists());
        assert!(from.join("sub").join("b.txt").exists());
        for (name, content) in [("a.txt", "one"), ("sub/b.txt", "two")] {
            let kept = std::fs::read_to_string(copy.join(name));
            assert_eq!(kept.expect("the copy"), content);
        }
    }

    #[tokio::test]
    async fn anything_that_differs_makes_it_none() {
        type Change = fn(&Path);
        let changes: [(&str, Change); 5] = [
            ("other bytes", |copy| write(&copy.join("a.txt"), "eno")),
            ("one more", |copy| write(&copy.join("c.txt"), "three")),
            ("one missing", |copy| {
                std::fs::remove_file(copy.join("sub").join("b.txt")).expect("remove");
            }),
            ("an empty folder missing", |copy| {
                std::fs::remove_dir(copy.join("empty")).expect("remove");
            }),
            ("a file for a folder", |copy| {
                std::fs::remove_dir(copy.join("empty")).expect("remove");
                write(&copy.join("empty"), "");
            }),
        ];
        for (what, change) in changes {
            let directory = tempfile::tempdir().expect("tempdir");
            let (from, copy) = (directory.path().join("from"), directory.path().join("copy"));
            extras(&from);
            extras(&copy);
            change(&copy);
            assert!(!is_copy(&from, &copy).await, "{what}");
            assert!(!is_copy(&copy, &from).await, "{what}, the other way");
        }
    }

    /// RD-1640-10: neither of the two is a copy of itself, at no level.
    #[cfg(unix)]
    #[tokio::test]
    async fn one_place_by_another_path_is_no_copy() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().expect("tempdir");
        let at = |name: &str| directory.path().join(name);
        extras(&at("from"));
        symlink(directory.path(), at("way")).expect("link");
        assert!(!is_copy(&at("from"), &at("way/from")).await);
        assert!(!is_copy(&at("from/a.txt"), &at("way/from/a.txt")).await);

        // Its file is the original's: a link, and a second name.
        write(&at("one/a.txt"), "one");
        std::fs::create_dir(at("linked")).expect("folder");
        symlink(at("one/a.txt"), at("linked/a.txt")).expect("link");
        assert!(!is_copy(&at("one"), &at("linked")).await);
        std::fs::create_dir(at("named")).expect("folder");
        std::fs::hard_link(at("one/a.txt"), at("named/a.txt")).expect("hard link");
        assert!(!is_copy(&at("one"), &at("named")).await);

        // The copy of a link to a file is that file.
        write(&at("copy/a.txt"), "one");
        assert!(is_copy(&at("linked"), &at("copy")).await);
        assert!(!is_copy(&at("copy"), &at("linked")).await);
    }
}
