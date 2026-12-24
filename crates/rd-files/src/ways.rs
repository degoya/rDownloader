//! Which entries of a folder a path leads through (RD-1660-11).
//!
//! A path can pass a folder that it does not end in: over a link that lies there, or over a link to
//! that one. Whoever moves such an entry away leaves the path leading nowhere, although nothing of
//! what it led to was touched. So the way is walked step by step, as the system does it.

use std::{
    collections::HashMap,
    ffi::OsString,
    fs,
    io::{Error, Result},
    path::{Component, Path, PathBuf},
};

use crate::same_place::same_spot;

/// How many links a way may have before it counts as a circle; Linux stops at as many.
const LINKS_AT_MOST: usize = 40;

/// Those of `entries`, files, folders or links, that the way to one of `folders` leads through. A
/// folder need not be there. A way that breaks off counts as far as it goes, and an entry that
/// cannot be told from one on the way is among them.
///
/// Where the entries and the ways are on one drive nothing is written. An empty file is created only
/// for an entry on another drive that has the same name and lies in a folder of the same name.
///
/// # Errors
///
/// When the walk itself ended abnormally.
pub async fn entries_on_the_way(
    entries: Vec<PathBuf>,
    folders: Vec<PathBuf>,
) -> Result<Vec<PathBuf>> {
    tokio::task::spawn_blocking(move || {
        let mut walk = Walk {
            entries,
            passed: Vec::new(),
        };
        // Many packages lie in one category: the way there is walked once.
        let mut around: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
        for folder in folders {
            let (Some(parent), Some(name)) = (folder.parent(), folder.file_name()) else {
                walk.along(PathBuf::new(), &folder);
                continue;
            };
            let start = around
                .entry(parent.to_path_buf())
                .or_insert_with(|| walk.along(PathBuf::new(), parent));
            if let Some(start) = start.clone() {
                walk.along(start, Path::new(name));
            }
        }
        walk.passed
    })
    .await
    .map_err(Error::other)
}

struct Walk {
    /// What is still looked for.
    entries: Vec<PathBuf>,
    passed: Vec<PathBuf>,
}

impl Walk {
    /// Goes from `start`, which has its links resolved, along `path`. Answers where that leads;
    /// `None` when the way breaks off.
    fn along(&mut self, start: PathBuf, path: &Path) -> Option<PathBuf> {
        let mut here = start;
        // The next step is the last one.
        let mut ahead = steps(path);
        let mut links = 0;
        while let Some(step) = ahead.pop() {
            match Path::new(&step).components().next() {
                Some(Component::Prefix(_) | Component::RootDir) => {
                    here.push(&step);
                    continue;
                }
                Some(Component::ParentDir) => {
                    here.pop();
                    continue;
                }
                Some(Component::Normal(_)) => {}
                Some(Component::CurDir) | None => continue,
            }
            let entry = here.join(&step);
            self.note(&entry);
            // One that is not there, or cannot be looked at, is no link that could be followed.
            if !fs::symlink_metadata(&entry).is_ok_and(|there| there.is_symlink()) {
                here = entry;
                continue;
            }
            links += 1;
            if links > LINKS_AT_MOST {
                return None;
            }
            ahead.extend(steps(&fs::read_link(&entry).ok()?));
        }
        Some(here)
    }

    fn note(&mut self, step: &Path) {
        let passed = &mut self.passed;
        self.entries.retain(|entry| {
            let on_the_way = same_spot(entry, step).unwrap_or(true);
            if on_the_way {
                passed.push(entry.clone());
            }
            !on_the_way
        });
    }
}

/// The steps of `path`, the first one last.
fn steps(path: &Path) -> Vec<OsString> {
    let mut steps: Vec<OsString> = path
        .components()
        .map(|step| step.as_os_str().to_owned())
        .collect();
    steps.reverse();
    steps
}

#[cfg(test)]
mod tests {
    use super::entries_on_the_way;

    #[tokio::test]
    async fn a_way_leads_through_the_folders_it_names() {
        let directory = tempfile::tempdir().expect("tempdir");
        let at = |name: &str| directory.path().join(name);
        std::fs::create_dir_all(at("release/HD/films")).expect("folders");
        std::fs::create_dir_all(at("else/HD")).expect("folders");
        std::fs::write(at("release/a.txt"), b"").expect("write");
        let entries = || vec![at("release/HD"), at("release/a.txt")];
        for (folder, passes) in [
            ("release/HD/films", true),
            ("release/HD", true),
            ("release/HD/missing/deep", true),
            ("release/../release/HD/films", true),
            ("release", false),
            ("else/HD", false),
            ("missing/HD", false),
        ] {
            let passed = entries_on_the_way(entries(), vec![at(folder)]).await;
            let expected = if passes {
                vec![at("release/HD")]
            } else {
                Vec::new()
            };
            assert_eq!(passed.expect("walked"), expected, "{folder}");
        }
        for folder in ["release/HD/films", "else/HD"] {
            let left = std::fs::read_dir(at(folder)).expect("list").count();
            assert_eq!(left, 0, "something was created in {folder}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_way_leads_through_the_links_it_follows() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().expect("tempdir");
        let at = |name: &str| directory.path().join(name);
        std::fs::create_dir_all(at("release/HD")).expect("folders");
        std::fs::create_dir_all(at("else/pkg")).expect("folders");
        symlink(at("else"), at("release/way")).expect("link");
        symlink("../../else", at("release/HD/deep")).expect("a relative link");
        symlink("release/way", at("detour")).expect("a link to the link");
        symlink(at("release"), at("named")).expect("a link to the folder");
        symlink("circle", at("release/circle")).expect("a circle");
        let all = ["way", "HD", "circle"].map(|name| at("release").join(name));
        for (folder, expected) in [
            ("release/way/pkg", Some("way")),
            ("release/HD/deep/pkg", Some("HD")),
            ("detour/pkg", Some("way")),
            ("named/way/pkg", Some("way")),
            ("release/circle/pkg", Some("circle")),
            // The same place, by a way of its own.
            ("else/pkg", None),
        ] {
            let folders = vec![at("else"), at(folder)];
            let passed = entries_on_the_way(all.to_vec(), folders).await;
            let expected: Vec<_> = expected
                .map(|name| at("release").join(name))
                .into_iter()
                .collect();
            assert_eq!(passed.expect("walked"), expected, "{folder}");
        }
    }
}
