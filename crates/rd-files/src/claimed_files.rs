//! Files that are somebody's, and whether a path is one of them (RD-1650-04).
//!
//! Whoever deletes, moves or renames in a folder that several packages have asks here with the
//! files the others have. A path counts by where it lies: the folder can be named through a link, a
//! second mount or in other case.

use std::{
    collections::HashMap,
    io::{Error, Result},
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::same_place;

/// The files, found by their name. An entry that is a folder stands for everything in it.
#[derive(Clone, Debug, Default)]
pub struct ClaimedFiles(Arc<HashMap<String, Vec<PathBuf>>>);

impl ClaimedFiles {
    /// `files` are absolute; one that is not there claims nothing.
    pub fn new(files: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut by_name: HashMap<String, Vec<PathBuf>> = HashMap::new();
        for file in files {
            if let Some(name) = folded_name(&file) {
                by_name.entry(name).or_default().push(file);
            }
        }
        Self(Arc::new(by_name))
    }

    /// Every file, in no particular order.
    pub fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.0.values().flatten()
    }

    /// Whether `path` is one of the files or lies in one that is a folder. The disk is read only
    /// when a name on the way to `path` is that of a file here.
    ///
    /// # Errors
    ///
    /// When two folders cannot be compared; the caller leaves the file alone then.
    pub async fn hold(&self, path: &Path) -> Result<bool> {
        if !path
            .ancestors()
            .filter_map(folded_name)
            .any(|name| self.0.contains_key(&name))
        {
            return Ok(false);
        }
        let (files, path) = (self.clone(), path.to_path_buf());
        tokio::task::spawn_blocking(move || files.hold_blocking(&path))
            .await
            .map_err(Error::other)?
    }

    fn hold_blocking(&self, path: &Path) -> Result<bool> {
        for entry in path.ancestors() {
            let Some(files) = folded_name(entry).and_then(|name| self.0.get(&name)) else {
                continue;
            };
            for file in files {
                if same_place::one_entry(entry, file)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

fn folded_name(path: &Path) -> Option<String> {
    path.file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::ClaimedFiles;

    async fn held(files: &ClaimedFiles, path: &Path) -> bool {
        files.hold(path).await.expect("an answer")
    }

    #[tokio::test]
    async fn a_file_is_held_by_its_place_and_not_by_its_name() {
        let temp = tempfile::tempdir().expect("tempdir");
        let at = |name: &str| temp.path().join(name);
        for folder in ["Release/Extras", "Other"] {
            std::fs::create_dir_all(at(folder)).expect("folder");
        }
        let files = ClaimedFiles::new([at("Release/film.mkv"), at("Release/Extras")]);
        for (path, expected) in [
            ("Release/film.mkv", true),
            ("Release/../Release/film.mkv", true),
            ("Release/Extras", true),
            ("Release/Extras/Deep/a.srt", true),
            ("Other/film.mkv", false),
            ("Release/film.mkv.1", false),
            ("Missing/film.mkv", false),
            ("Release", false),
        ] {
            assert_eq!(held(&files, &at(path)).await, expected, "{path}");
        }
        assert!(!held(&ClaimedFiles::default(), &at("Release/film.mkv")).await);
        assert_eq!(files.paths().count(), 2);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_file_is_held_through_a_link_to_its_folder() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (real, way) = (temp.path().join("real"), temp.path().join("way"));
        std::fs::create_dir_all(real.join("Extras")).expect("folder");
        std::os::unix::fs::symlink(&real, &way).expect("link");
        let files = ClaimedFiles::new([way.join("film.mkv"), way.join("Extras")]);
        assert!(held(&files, &real.join("film.mkv")).await);
        assert!(held(&files, &real.join("Extras/a.srt")).await);
        assert!(!held(&files, &real.join("film 2.mkv")).await);
    }
}
