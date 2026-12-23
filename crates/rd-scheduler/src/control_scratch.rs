//! The scratch files an external tool leaves beside its target file, and which of them are a
//! file's own to delete.

use std::path::{Path, PathBuf};

use anyhow::Result;
use rd_core::DownloadFile;
use rd_db::FolderFile;

use super::removal::{open_destination, remove_file_if_present};

/// The scratch files in the package folder that carry `file`'s name, for
/// [`discard_scratch_files`] to delete.
///
/// yt-dlp writes its stream fragments as `<stem>.f137.mp4.part` and its resume state as
/// `<stem>.info.json.ytdl` next to the output rather than into the staging directory, so a
/// reset that ignored them would resume a half-merged stream. Only those two suffixes are
/// considered, and only below the file's own stem and a dot - everything else in a package
/// folder is downloaded data.
pub(super) async fn scratch_files(destination: &str, file: &DownloadFile) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let stem = file_stem(&file.file_name);
    if stem.is_empty() {
        return Ok(found);
    }
    let own = format!("{stem}.");
    let Some(root) = open_destination(destination).await? else {
        return Ok(found);
    };
    let mut entries = tokio::fs::read_dir(root.path()).await?;
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with(&own) && (name.ends_with(".part") || name.ends_with(".ytdl")) {
            found.push(entry.path());
        }
    }
    Ok(found)
}

/// Removes the scratch files `found` for `file`, but those that are a neighbour's.
///
/// `neighbours` are the other downloads writing into the same folder, read after the files were
/// found. A bare prefix match took `Episode 10.f137.mp4.part` for a scratch file of `Episode 1`;
/// the dot rules that out, and a neighbour whose stem is longer (`Episode 1.5`) or the same and
/// still running keeps its files.
pub(super) async fn discard_scratch_files(
    file: &DownloadFile,
    found: &[PathBuf],
    neighbours: &[FolderFile],
) -> Result<()> {
    let stem = file_stem(&file.file_name);
    let protected = neighbours
        .iter()
        .filter_map(|neighbour| {
            let other = file_stem(&neighbour.file_name);
            (other.len() > stem.len() || (other == stem && neighbour.state.is_working()))
                .then(|| format!("{other}."))
        })
        .collect::<Vec<_>>();
    for path in found {
        let spared = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_none_or(|name| {
                protected
                    .iter()
                    .any(|other| name.starts_with(other.as_str()))
            });
        if !spared {
            remove_file_if_present(path).await?;
        }
    }
    Ok(())
}

fn file_stem(file_name: &str) -> &str {
    Path::new(file_name)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or(file_name)
}

#[cfg(test)]
#[path = "control_scratch_tests.rs"]
mod tests;
