//! The names yt-dlp is on its way to (RD-1630-04).
//!
//! A video's name is taken before yt-dlp starts and is on disk only at the end, when yt-dlp
//! renames its file there itself, over whatever has come to lie under it. So a file the queue
//! puts into that folder passes over the name as if it were taken.

use std::path::{Path, PathBuf};

use anyhow::Result;
use rd_core::{DownloadId, PackageId};
use rd_files::{collision_free_path_beside, parse_archive_volume, resolved_folder};

use crate::SchedulerHandle;

/// Endings of what belongs to a set or says something about one; yt-dlp writes none of them,
/// and their names have to keep matching.
const OF_A_SET: &[&str] = &["nfo", "nzb", "par2", "sfv", "torrent"];

/// The names of one folder that unfinished videos are being written to, without the extension,
/// which is yt-dlp's to choose, and in lower case.
#[derive(Debug, Default)]
pub(crate) struct PromisedNames(Vec<String>);

impl PromisedNames {
    /// Whether `name` may be the one a video ends under.
    pub(crate) fn holds(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        let Some((stem, ending)) = name.rsplit_once('.') else {
            return false;
        };
        self.0.iter().any(|promised| promised == stem)
            && !OF_A_SET.contains(&ending)
            && parse_archive_volume(&name).is_none()
    }

    /// The next free name for `name` in `folder` that is not promised either.
    pub(crate) fn free_path(&self, folder: &Path, name: &str) -> PathBuf {
        collision_free_path_beside(folder, name, |candidate| self.holds(candidate))
    }
}

/// Whose promises do not count, because the file to be placed is theirs.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Own {
    File(DownloadId),
    /// A package nothing of which runs: its move brings what yt-dlp itself left.
    Package(PackageId),
}

impl SchedulerHandle {
    /// The names in `folder` promised to others than `own`. Asked with the folder's
    /// turn held, which yt-dlp's name is chosen under as well.
    pub(crate) async fn promised_names(&self, folder: &Path, own: Own) -> Result<PromisedNames> {
        let mut outputs = self.database.unfinished_media_outputs().await?;
        let (file, package) = match own {
            Own::File(id) => (id.to_string(), String::new()),
            Own::Package(id) => (String::new(), id.to_string()),
        };
        outputs.retain(|held| held.download_id != file && held.package_id != package);
        if outputs.is_empty() {
            return Ok(PromisedNames::default());
        }
        let here = resolved_folder(folder).await;
        let mut names = Vec::new();
        for held in outputs {
            let path = Path::new(&held.destination).join(held.output);
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                continue;
            };
            if parent == folder || resolved_folder(parent).await == here {
                names.push(name.to_string_lossy().to_lowercase());
            }
        }
        Ok(PromisedNames(names))
    }
}

#[cfg(test)]
mod tests {
    use super::PromisedNames;

    #[test]
    fn a_promise_covers_the_name_with_any_extension_of_a_video() {
        let promised = PromisedNames(vec!["trailer".to_owned(), "film.2023".to_owned()]);
        for name in ["Trailer.mp4", "trailer.WEBM", "Film.2023.mkv"] {
            assert!(promised.holds(name), "{name}");
        }
        for name in [
            "Trailer",
            "Trailer (1).mp4",
            "Trailer.2023.mp4",
            "Film.mkv",
            "Trailer.rar",
            "Trailer.r00",
            "Trailer.part1.rar",
            "Trailer.par2",
        ] {
            assert!(!promised.holds(name), "{name}");
        }
    }

    #[test]
    fn the_free_name_is_not_a_promised_one_either() {
        let directory = tempfile::tempdir().expect("tempdir");
        let promised = PromisedNames(vec!["trailer".to_owned(), "trailer (1)".to_owned()]);
        assert_eq!(
            promised.free_path(directory.path(), "Trailer.mp4"),
            directory.path().join("Trailer (2).mp4")
        );
    }
}
