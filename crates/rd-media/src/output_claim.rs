//! The name a media download writes to, its alone (RD-1620-12).
//!
//! Two pages of one title in one folder used to meet in one name: yt-dlp found the first
//! video's file, answered "already downloaded" with success, and the second download stood as
//! finished with nothing fetched; run at once, both wrote the same `.part`. A download now takes
//! a free name before yt-dlp starts, the wanted one or the next `name (n)`, and the store keeps
//! it: a pause, a retry and a restart come back to it, where yt-dlp finds its own `.part`.
//!
//! What is claimed is the name without its extension. The extension is yt-dlp's to choose, and
//! everything it writes on the way - the two streams of a merge, the source of an extracted
//! soundtrack, subtitles, thumbnails, `.part` files - begins with the same name and a dot. For
//! the same reason a video and a soundtrack of one title do not share a name: yt-dlp may fetch
//! the soundtrack as `name.mp4`, and deletes that file once it is converted.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rd_core::DownloadFile;
use rd_db::Database;

/// How many numbered names are tried, as `rd_files::collision_free_path` does.
const MAX_NUMBER: u32 = 10_000;

/// Extensions of what accompanies a video, and of what is not finished yet.
const COMPANIONS: &[&str] = &[
    "ass",
    "description",
    "jpeg",
    "jpg",
    "json",
    "json3",
    "lrc",
    "nfo",
    "part",
    "png",
    "srt",
    "srv1",
    "srv2",
    "srv3",
    "ssa",
    "ttml",
    "txt",
    "vtt",
    "webp",
    "ytdl",
];

/// Claims the path `file` is written to, without its extension: the one it already holds, or
/// `wanted`, or the next free `wanted (n)`. The row then carries the name it got.
pub(crate) async fn claim(
    database: &Database,
    file: &DownloadFile,
    directory: &Path,
    wanted: &Path,
    ext: &str,
) -> Result<PathBuf> {
    let parent = wanted.parent().unwrap_or(directory);
    let leaf = leaf_of(wanted)?;
    let mut names = names_in(parent).await;
    // Bytes the row counts are its own work; a row that was reset counts none.
    let has_run = file.committed_bytes.get() > 0;
    let mut stem = leaf;
    let mut first = 0;
    if let Some(held) = database.claimed_media_output(file.id).await? {
        let held = directory.join(held);
        let held_leaf = leaf_of(&held)?;
        // The claim named the row; a row that asks for another name was renamed by hand since.
        let row = row_stem(file);
        let renamed = row != Some(held_leaf) && row == Some(leaf);
        if held.parent() == Some(parent) && continues(held_leaf, leaf) && !renamed {
            // A reset that kept the finished file asks for a second copy beside it.
            if (has_run || !finished(&names, held_leaf))
                && take(database, file, directory, &held, ext).await?
            {
                return Ok(held);
            }
            if held_leaf == leaf {
                (stem, first) = split_number(leaf);
            }
        }
    } else if has_run && take(database, file, directory, wanted, ext).await? {
        // The row ran before names were claimed, and what lies there is its own.
        return Ok(wanted.to_owned());
    }
    for number in first..MAX_NUMBER {
        let name = if number == 0 {
            stem.to_owned()
        } else {
            format!("{stem} ({number})")
        };
        if occupied(&names, &name) {
            continue;
        }
        let path = parent.join(&name);
        if !take(database, file, directory, &path, ext).await? {
            continue;
        }
        // Again now that nobody else can take it: the download that held it may have finished
        // since the folder was read.
        names = names_in(parent).await;
        if !occupied(&names, &name) {
            return Ok(path);
        }
    }
    bail!("no free name for the download in its folder");
}

fn row_stem(file: &DownloadFile) -> Option<&str> {
    Path::new(&file.file_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
}

/// Whether `held` is `wanted`, or `wanted` with the number a claim put behind it.
fn continues(held: &str, wanted: &str) -> bool {
    held == wanted || matches!(split_number(held), (stem, number) if number > 0 && stem == wanted)
}

/// `name (3)` as `("name", 3)`; a name without a number has 0.
fn split_number(name: &str) -> (&str, u32) {
    name.strip_suffix(')')
        .and_then(|rest| rest.rsplit_once(" ("))
        .filter(|(stem, _)| !stem.is_empty())
        .and_then(|(stem, digits)| {
            let number: u32 = digits.parse().ok()?;
            // Exactly what the claim writes: `(007)` belongs to a title.
            (number > 0 && number < MAX_NUMBER && number.to_string() == digits)
                .then_some((stem, number))
        })
        .unwrap_or((name, 0))
}

fn leaf_of(path: &Path) -> Result<&str> {
    path.file_name()
        .and_then(|name| name.to_str())
        .context("output file name is not UTF-8")
}

/// Records `path` as `file`'s own; `false` while another unfinished download holds it.
async fn take(
    database: &Database,
    file: &DownloadFile,
    directory: &Path,
    path: &Path,
    ext: &str,
) -> Result<bool> {
    let output = path
        .strip_prefix(directory)
        .context("output path is outside the package folder")?
        .components()
        .map(|part| part.as_os_str().to_str())
        .collect::<Option<Vec<_>>>()
        .context("output path is not UTF-8")?
        .join("/");
    let name = leaf_of(path)?;
    let row = Path::new(&file.file_name);
    let file_name = if row.file_stem().and_then(|stem| stem.to_str()) == Some(name) {
        file.file_name.clone()
    } else {
        let ext = row.extension().and_then(|ext| ext.to_str()).unwrap_or(ext);
        format!("{name}.{ext}")
    };
    database
        .claim_media_output(file.id, output, file_name)
        .await
}

/// The names in `directory`, in lower case: Windows and macOS do not tell the cases apart. A
/// folder that is not there yet has none.
async fn names_in(directory: &Path) -> Vec<String> {
    let mut names = Vec::new();
    let Ok(mut entries) = tokio::fs::read_dir(directory).await else {
        return names;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        names.push(entry.file_name().to_string_lossy().to_lowercase());
    }
    names
}

/// Whether one of `names` is something yt-dlp writes, or would take for its own, when it
/// downloads to `stem`.
fn occupied(names: &[String], stem: &str) -> bool {
    endings(names, stem).any(|ending| belongs(&ending))
}

/// Whether a finished file of `stem` is among `names`, not just what is left of an attempt.
fn finished(names: &[String], stem: &str) -> bool {
    endings(names, stem).any(|ending| matches!(ending[..], [ext] if !COMPANIONS.contains(&ext)))
}

/// What follows `stem.` in the names that begin with it, split at the dots.
fn endings<'a>(names: &'a [String], stem: &str) -> impl Iterator<Item = Vec<&'a str>> {
    let prefix = format!("{}.", stem.to_lowercase());
    names
        .iter()
        .filter_map(move |name| name.strip_prefix(prefix.as_str()))
        .map(|rest| rest.split('.').collect())
}

/// Whether a name's ending is one of yt-dlp's: `mp4`, `mp4.part`, `f137.mp4`, `temp.mp4`,
/// `en.vtt`, `info.json`. A longer title of its own (`Film.2023.mp4` beside `Film`) is not.
fn belongs(ending: &[&str]) -> bool {
    let unfinished = ending
        .iter()
        .any(|part| matches!(*part, "part" | "ytdl") || part.starts_with("part-frag"));
    if unfinished {
        return true;
    }
    match ending {
        [_] | ["temp", _] => true,
        [first, ext] => is_format(first) || COMPANIONS.contains(ext),
        _ => false,
    }
}

/// `f137`, `fhls-720p`: the format id yt-dlp puts into the name of one stream of a merge.
fn is_format(part: &str) -> bool {
    part.strip_prefix('f').is_some_and(|id| {
        id.contains(|c: char| c.is_ascii_digit())
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    })
}

#[cfg(test)]
mod tests {
    use super::{continues, finished, occupied, split_number};

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_lowercase()).collect()
    }

    #[test]
    fn everything_yt_dlp_writes_beside_the_file_occupies_its_name() {
        for name in [
            "Trailer.mp4",
            "trailer.MKV",
            "Trailer.mp4.part",
            "Trailer.mp4.ytdl",
            "Trailer.f137.mp4",
            "Trailer.fhls-720p.mp4.part",
            "Trailer.f137.mp4.part-Frag3",
            "Trailer.temp.mp4",
            "Trailer.en.vtt",
            "Trailer.en-US.srt",
            "Trailer.webp",
            "Trailer.info.json",
        ] {
            assert!(occupied(&names(&[name]), "Trailer"), "{name}");
        }
        for name in [
            "Trailer",
            "Trailer 2.mp4",
            "Trailer (1).mp4",
            "Trailer.2023.mp4",
            "Trailer.final.mp4",
            "Trailer.part1.rar",
            "Other.mp4",
        ] {
            assert!(!occupied(&names(&[name]), "Trailer"), "{name}");
        }
    }

    #[test]
    fn leftovers_of_an_attempt_are_not_a_finished_file() {
        assert!(finished(&names(&["clip.mp4"]), "clip"));
        assert!(!finished(
            &names(&["clip.mp4.part", "clip.f137.mp4", "clip.en.vtt", "clip.webp"]),
            "clip"
        ));
    }

    #[test]
    fn a_held_name_is_the_wanted_one_or_its_number() {
        assert!(continues("clip", "clip"));
        assert!(continues("clip (2)", "clip"));
        assert!(continues("clip (2)", "clip (2)"));
        assert!(!continues("clip (2)", "renamed"));
        assert_eq!(split_number("clip (12)"), ("clip", 12));
        assert_eq!(split_number("Film (007)"), ("Film (007)", 0));
        assert_eq!(split_number("clip"), ("clip", 0));
        assert_eq!(split_number(" (1)"), (" (1)", 0));
    }
}
