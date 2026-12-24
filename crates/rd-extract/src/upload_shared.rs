//! What an upload leaves alone (RD-1650-05): files nobody has finished, and with "move" every
//! folder another package may have files in.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::{
    Inner,
    steps::{Outcome, codes},
};

/// The beginnings of the working folders and probe files in a package folder: running transfers,
/// and archives that are being unpacked.
const WORKING: [&str; 2] = [".rdownloader", rd_postprocess::STAGING_PREFIX];

/// The end of an unfinished file's name, whatever its case.
const UNFINISHED: &str = ".part";

/// Whether `name` is a working folder's or a probe file's.
pub(crate) fn is_working_name(name: &str) -> bool {
    WORKING.iter().any(|working| name.starts_with(working))
}

/// Whether `relative` (`/` between folders) is neither uploaded nor deleted.
fn stays_here(relative: &str) -> bool {
    relative.split('/').any(is_working_name)
        || relative
            .len()
            .checked_sub(UNFINISHED.len())
            .and_then(|at| relative.get(at..))
            .is_some_and(|end| end.eq_ignore_ascii_case(UNFINISHED))
}

/// [`stays_here`] as rclone's `--exclude` patterns. One without a leading `/` holds at any depth.
pub(crate) fn rclone_excludes() -> Vec<String> {
    let mut patterns = vec!["*.[pP][aA][rR][tT]".to_owned()];
    for working in WORKING {
        patterns.push(format!("{working}*"));
        patterns.push(format!("{working}*/**"));
    }
    patterns
}

/// The files of the package folder an upload takes, relative to it.
pub(crate) async fn files_to_upload(directory: &Path) -> Vec<String> {
    let mut files = crate::package_job::package_file_names(directory).await;
    files.retain(|file| !stays_here(file));
    files
}

/// The name of another package that may have files in `directory`, so that nothing may be deleted
/// there. Asked before the upload, because that package may be gone from the queue at its end with
/// its files uploaded, and again right before anything is deleted, because one may have come.
pub(crate) async fn other_package(
    inner: &Inner,
    owner: &str,
    directory: &Path,
) -> Result<Option<String>> {
    let id: rd_core::PackageId = owner.parse().context("owner is not a package id")?;
    let mut neighbours = inner.database.folder_neighbours(id, directory).await?;
    Ok((!neighbours.is_empty()).then(|| neighbours.swap_remove(0).name))
}

/// What the step says when a move only copied because of the package named `other`.
pub(crate) fn kept_for(other: &str) -> Outcome<'static> {
    Outcome::new(
        codes::UPLOAD_KEPT_SHARED,
        &[("package", other.to_owned())],
        format!(
            "uploaded and kept locally: the package \"{other}\" may also have files in this folder"
        ),
    )
}

/// Removes the folders below `directory` that hold nothing, as `rclone move` does with
/// `--delete-empty-src-dirs`; the package folder itself and the working folders stay.
pub(crate) async fn remove_empty_folders(directory: &Path) {
    let mut folders: Vec<PathBuf> = Vec::new();
    let mut pending = vec![directory.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let Ok(mut entries) = tokio::fs::read_dir(&folder).await else {
            continue;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            // `DirEntry::file_type` does not follow a link.
            if entry.file_type().await.is_ok_and(|kind| kind.is_dir())
                && !stays_here(&entry.file_name().to_string_lossy())
            {
                folders.push(entry.path());
                pending.push(entry.path());
            }
        }
    }
    // A folder was found after the one around it, so backwards every folder comes after what is
    // in it. `remove_dir` refuses one that is not empty.
    for folder in folders.into_iter().rev() {
        let _ = tokio::fs::remove_dir(folder).await;
    }
}

#[cfg(test)]
mod tests {
    use super::{rclone_excludes, remove_empty_folders, stays_here};

    #[test]
    fn working_folders_and_unfinished_files_stay() {
        for stays in [
            ".rdownloader/0199.part",
            ".rdownloader-0199/segment",
            "Film/.rdownloader/0199",
            ".rd-x0199/film.mkv",
            "Film/.rd-xd0199/film.mkv",
            "film.mkv.part",
            "Film/FILM.PART",
            ".part",
        ] {
            assert!(stays_here(stays), "{stays}");
        }
        for goes in [
            "film.mkv",
            "Film.part1.rar",
            "recording.part001.ts",
            "part",
            "Film.part/film.mkv",
            "rdownloader.txt",
            "\u{fc}\u{fc}\u{fc}",
        ] {
            assert!(!stays_here(goes), "{goes}");
        }
    }

    #[test]
    fn rclone_is_told_the_same() {
        assert_eq!(
            rclone_excludes(),
            [
                "*.[pP][aA][rR][tT]",
                ".rdownloader*",
                ".rdownloader*/**",
                ".rd-x*",
                ".rd-x*/**",
            ]
        );
    }

    #[tokio::test]
    async fn only_empty_folders_go() {
        let package = tempfile::tempdir().expect("tempdir");
        let at = |name: &str| package.path().join(name);
        std::fs::create_dir_all(at("a/b/c")).expect("folders");
        std::fs::create_dir_all(at("kept/empty")).expect("folders");
        std::fs::create_dir_all(at(".rdownloader")).expect("folder");
        std::fs::write(at("kept/film.mkv"), b"f").expect("file");
        remove_empty_folders(package.path()).await;
        assert!(!at("a").exists());
        assert!(!at("kept/empty").exists());
        assert!(at("kept/film.mkv").is_file());
        assert!(at(".rdownloader").is_dir());
        assert!(package.path().is_dir());
    }
}
