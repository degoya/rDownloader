//! The names yt-dlp is on its way to (RD-1630-04).
//!
//! A video's name is taken before yt-dlp starts and is on disk only at the end, when yt-dlp
//! renames its file there itself, over whatever has come to lie under it. So a file the queue
//! puts into that folder passes over the name as if it were taken.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::Result;
use rd_core::{DownloadId, PackageId};
use rd_files::{collision_free_path_beside, parse_archive_volume, resolved_folder};
use tokio::{sync::Mutex, task::JoinHandle};

use crate::SchedulerHandle;

/// Endings of what belongs to a set or says something about one; yt-dlp writes none of them,
/// and their names have to keep matching.
const OF_A_SET: &[&str] = &["nfo", "nzb", "par2", "sfv", "torrent"];

/// How long the folder of an unfinished video may take to say where it leads.
const ANSWERS_WITHIN: Duration = Duration::from_secs(5);

/// The folders that did not say so in time, with the thread that still waits for each. The one
/// who asks holds the turn at another folder, which a share that stopped answering must not hold
/// up (RD-1640-06); and it is asked again only once it has answered, so it keeps one thread.
#[derive(Default)]
pub(crate) struct SilentFolders(Mutex<HashMap<PathBuf, JoinHandle<PathBuf>>>);

impl SilentFolders {
    /// Where `folder` leads, by `resolving`; `None` while it does not answer.
    async fn ask(
        &self,
        folder: &Path,
        resolving: impl Future<Output = PathBuf> + Send + 'static,
        within: Duration,
    ) -> Option<PathBuf> {
        {
            let mut silent = self.0.lock().await;
            silent.retain(|_, asked| !asked.is_finished());
            if silent.contains_key(folder) {
                return None;
            }
        }
        let mut asked = tokio::spawn(resolving);
        if let Ok(answer) = tokio::time::timeout(within, &mut asked).await {
            return answer.ok();
        }
        tracing::warn!(folder = %folder.display(), "the folder of a video does not answer");
        self.0.lock().await.insert(folder.to_path_buf(), asked);
        None
    }
}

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
    ///
    /// A folder that does not say where it leads may be this one, so its names count: at worst
    /// a file gets a number it did not need.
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
            let leads_here = parent == folder || {
                let asked = parent.to_path_buf();
                let resolving = async move { resolved_folder(&asked).await };
                self.silent_folders
                    .ask(parent, resolving, ANSWERS_WITHIN)
                    .await
                    .is_none_or(|parent| parent == here)
            };
            if leads_here {
                names.push(name.to_string_lossy().to_lowercase());
            }
        }
        Ok(PromisedNames(names))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        path::{Path, PathBuf},
        time::Duration,
    };

    use super::{PromisedNames, SilentFolders};

    /// RD-1640-06: a share that does not answer is waited for once, not by everybody who puts a
    /// file into another folder, and asked again when it has answered.
    #[tokio::test]
    async fn a_folder_that_does_not_answer_is_left_alone_until_it_does() {
        let silent = SilentFolders::default();
        let share = Path::new("/mnt/share");
        let (answer, wait) = tokio::sync::oneshot::channel::<PathBuf>();
        let hanging = async move { wait.await.expect("an answer") };
        let asked = silent.ask(share, hanging, Duration::from_millis(20));
        assert_eq!(asked.await, None);
        let again = async { PathBuf::from("/films") };
        let asked = silent.ask(share, again, Duration::from_secs(20)).await;
        assert_eq!(asked, None, "asked although it has not answered yet");

        answer.send(PathBuf::from("/late")).expect("it answers");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let resolving = async { PathBuf::from("/films") };
            let asked = silent.ask(share, resolving, Duration::from_secs(20)).await;
            if asked.as_deref() == Some(Path::new("/films")) {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "never asked again");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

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
