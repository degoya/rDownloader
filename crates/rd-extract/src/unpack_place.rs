//! Moving an unpacked set into its folder, and which files there are whose (RD-1650-06).
//!
//! Before anything is moved, the set's step records what will be the archive's (its `checkpoint`,
//! see [`encode`]). So a later run, after a stop or by hand, tells the files at a name it wants
//! apart: one that is this archive's own is replaced, whole or cut short; one that another archive
//! of the package put there stays, and the incoming file gets another name unless it holds the
//! same bytes; one that is nobody's was in the folder before and is replaced.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use rd_core::{PostprocessKind, PostprocessState, PostprocessStep};
use rd_postprocess::{
    ArchiveSet, ExtractionReport, MergeContext, Placed, RenamedEntry, plan_merge,
};
use serde_json::{Value, json};

use super::UnpackContext;
use crate::{
    Inner,
    direct_unpack::Staged,
    plugin_step::relative_name,
    steps::{Outcome, codes, path_string, truncate},
};

/// How many renamed entries the step names; the rest is in its count.
const NAMED_AT_MOST: usize = 3;

/// A set on its way into its folder, and the step it is recorded under.
pub(super) struct Target<'a> {
    pub(super) set: &'a ArchiveSet,
    pub(super) destination: &'a Path,
    pub(super) kind: PostprocessKind,
    pub(super) source: &'a str,
}

/// A set that is in its folder.
pub(super) struct Unpacked {
    report: ExtractionReport,
    /// What the set put there.
    pub(super) placed: Placed,
}

impl Unpacked {
    /// The files the set's content is in now, and the folders that came with it, below
    /// `destination`.
    pub(super) fn content(&self, destination: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let below = |path: &PathBuf| destination.join(path);
        let placed = &self.placed;
        let files = placed.files.iter().chain(&placed.already);
        let folders = placed.folders.iter().map(below);
        (
            files.map(below).collect(),
            folders.chain([destination.to_path_buf()]).collect(),
        )
    }
}

/// What a finished unpack step recorded: the set's files and the folders that came with it.
pub(super) fn recorded(step: &PostprocessStep, directory: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let record = step.checkpoint.as_deref().unwrap_or_default();
    let placed = decode(record, Path::new(""));
    let below = |paths: Vec<PathBuf>| -> Vec<PathBuf> {
        paths.iter().map(|path| directory.join(path)).collect()
    };
    (below(placed.files), below(placed.folders))
}

/// Whether `step` finished unpacking a set and its record is one a later start goes on from: with
/// the inner archives among its files, when its own archive is gone (RD-1650-31).
pub(super) fn goes_on(step: &PostprocessStep) -> bool {
    let record = step.checkpoint.as_deref().unwrap_or_default();
    let record: Value = serde_json::from_slice(record).unwrap_or_default();
    is_unpacked(step) && record["goes_on"] == true
}

/// Whether `step` finished unpacking a set.
pub(super) fn is_unpacked(step: &PostprocessStep) -> bool {
    unpacks(step.kind) && step.state == PostprocessState::Completed
}

/// Moves a direct unpack into place: `Some` once it is there, `None` when the move failed and the
/// set has to be unpacked the normal way. That way replaces whatever the failed move already put
/// there, as a rerun after a crash does.
pub(super) async fn adopt(
    inner: &Inner,
    context: &UnpackContext<'_>,
    target: &Target<'_>,
    staged: &Staged,
) -> Result<Option<Unpacked>> {
    // A stop here leaves the whole tree in staging and nothing at the destination; the next
    // start removes the staging and unpacks the set the normal way (recovery matrix).
    rd_core::failpoint!(
        "postprocess.before_direct_unpack_adopted",
        || anyhow::anyhow!("crash point")
    );
    match move_in(inner, context, target, Some(&staged.staging), staged.report).await? {
        Ok(unpacked) => Ok(Some(unpacked)),
        Err(error) => {
            tracing::warn!(%error, "a direct unpack could not be moved into place; unpacking again");
            Ok(None)
        }
    }
}

/// Moves the tree in `staging` into the set's folder. The inner result is the move's; the outer
/// one is an error of the database.
pub(super) async fn move_in(
    inner: &Inner,
    context: &UnpackContext<'_>,
    target: &Target<'_>,
    staging: Option<&Path>,
    report: ExtractionReport,
) -> Result<Result<Unpacked>> {
    let staging = staging
        .context("an unpacked set has no staging directory")?
        .to_path_buf();
    let below = target
        .destination
        .strip_prefix(context.directory)
        .unwrap_or(Path::new(""));
    let known = known(inner, context, target, below).await?;
    // The long form for the moves as well: an extracted tree that only fits under `\\?\` cannot be
    // moved into place with a path that does not.
    let folder = rd_files::long_path(target.destination);
    let planned = tokio::task::spawn_blocking(move || plan_merge(&staging, &folder, &known));
    let plan = match planned.await? {
        Ok(plan) => plan,
        Err(error) => return Ok(Err(error)),
    };
    inner
        .database
        .checkpoint_postprocess_with(
            context.owner.to_owned(),
            target.kind,
            target.source.to_owned(),
            PostprocessState::Running,
            Some(path_string(target.destination)?),
            None,
            Some(encode(plan.placed(), below)),
        )
        .await?;
    // A stop here, or between two moves, leaves the record of files that are not all there; the
    // next start unpacks the set again and gives every file the same place (recovery matrix).
    rd_core::failpoint!("postprocess.before_unpack_moved", || anyhow::anyhow!(
        "crash point"
    ));
    let placed = tokio::task::spawn_blocking(move || plan.carry_out()).await?;
    Ok(placed.map(|placed| Unpacked { report, placed }))
}

/// What the steps of the package's archives say about the folder `below` the package folder.
async fn known(
    inner: &Inner,
    context: &UnpackContext<'_>,
    target: &Target<'_>,
    below: &Path,
) -> Result<MergeContext> {
    let mut known = MergeContext {
        needed: [&target.set.volumes[..], &context.needed].concat(),
        ..MergeContext::default()
    };
    for step in inner.database.list_postprocess_steps(context.owner).await? {
        let placed = match &step.checkpoint {
            Some(record) if unpacks(step.kind) => decode(record, below),
            _ => continue,
        };
        if step.kind == target.kind && step.source_path == target.source {
            known.own = placed;
        } else {
            known.others.extend(placed.files);
        }
    }
    Ok(known)
}

const fn unpacks(kind: PostprocessKind) -> bool {
    matches!(
        kind,
        PostprocessKind::ExtractZip
            | PostprocessKind::ExtractSevenZip
            | PostprocessKind::ExtractRar
    )
}

/// `{"files": [path, …], "folders": [path, …], "replaced": [path, …], "renamed": [[path in the
/// archive, path], …], "goes_on": true}`, the paths below the package folder with `/` between folders, so they hold
/// when that folder is renamed. `rd_db`'s `unpacked_files` reads `files` too, and [`goes_on`] says
/// what the last one is for.
fn encode(placed: &Placed, below: &Path) -> Vec<u8> {
    let path = |path: &Path| relative_name(&below.join(path));
    json!({
        "files": placed.files.iter().map(|file| path(file)).collect::<Vec<_>>(),
        "folders": placed.folders.iter().map(|folder| path(folder)).collect::<Vec<_>>(),
        "replaced": placed.replaced.iter().map(|file| path(file)).collect::<Vec<_>>(),
        "renamed": placed
            .renamed
            .iter()
            .map(|entry| [relative_name(&entry.from), path(&entry.to)])
            .collect::<Vec<_>>(),
        "goes_on": true,
    })
    .to_string()
    .into_bytes()
}

/// The part of a record that is about the folder `below`. One that cannot be read says nothing; in
/// one without `replaced` nothing shows that a file was new, so all of them count as replaced.
fn decode(record: &[u8], below: &Path) -> Placed {
    let record: Value = serde_json::from_slice(record).unwrap_or_default();
    let entries = |name: &str| record[name].as_array().cloned().unwrap_or_default();
    let place = |path: &Value| -> Option<PathBuf> {
        let path = Path::new(path.as_str()?).strip_prefix(below).ok()?;
        Some(path.to_path_buf())
    };
    let marked = if record["replaced"].is_array() {
        "replaced"
    } else {
        "files"
    };
    Placed {
        files: entries("files").iter().filter_map(place).collect(),
        replaced: entries(marked).iter().filter_map(place).collect(),
        folders: entries("folders").iter().filter_map(place).collect(),
        renamed: entries("renamed")
            .iter()
            .filter_map(|entry| {
                Some(RenamedEntry {
                    from: PathBuf::from(entry[0].as_str()?),
                    to: place(&entry[1])?,
                })
            })
            .collect(),
        ..Placed::default()
    }
}

/// What a finished set has to say: how much it was, and what is stored under another name.
pub(super) fn completed_outcome(code: &'static str, unpacked: &Unpacked) -> Outcome<'static> {
    let report = &unpacked.report;
    let renamed = &unpacked.placed.renamed;
    let mut params = vec![
        ("count", report.files.to_string()),
        ("bytes", report.uncompressed_bytes.to_string()),
    ];
    let message = format!("files={} bytes={}", report.files, report.uncompressed_bytes);
    if renamed.is_empty() {
        return Outcome::new(code, &params, message);
    }
    let names = truncate(first_names(renamed));
    let message = format!("{message} renamed={}: {names}", renamed.len());
    params.push(("renamed", renamed.len().to_string()));
    params.push(("names", names));
    Outcome::new(codes::UNPACK_COMPLETED_RENAMED, &params, message)
}

/// `a.zip → a (1).zip, …`, the paths below the folder the set was unpacked into.
fn first_names(renamed: &[RenamedEntry]) -> String {
    let mut names: Vec<String> = renamed
        .iter()
        .take(NAMED_AT_MOST)
        .map(|entry| {
            format!(
                "{} → {}",
                relative_name(&entry.from),
                relative_name(&entry.to)
            )
        })
        .collect();
    if renamed.len() > NAMED_AT_MOST {
        names.push("…".to_owned());
    }
    names.join(", ")
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use rd_postprocess::{Placed, RenamedEntry};

    use super::{decode, encode, first_names};

    fn renamed(name: &str) -> RenamedEntry {
        RenamedEntry {
            from: format!("{name}.txt").into(),
            to: format!("{name} (1).txt").into(),
        }
    }

    /// A record is read for the folder a set goes into: the package folder or one below it.
    #[test]
    fn a_record_comes_back_for_its_folder() {
        let placed = Placed {
            files: vec![PathBuf::from("CD1/film.mkv"), PathBuf::from("a (1).txt")],
            folders: vec![PathBuf::from("CD1")],
            replaced: vec![PathBuf::from("a (1).txt")],
            renamed: vec![renamed("a")],
            ..Placed::default()
        };
        let own_folder = encode(&placed, Path::new("Film"));
        assert_eq!(decode(&own_folder, Path::new("Film")), placed);
        assert_eq!(decode(&own_folder, Path::new("Other")), Placed::default());
        assert_eq!(
            decode(&own_folder, Path::new("")).files,
            ["Film/CD1/film.mkv", "Film/a (1).txt"].map(PathBuf::from)
        );
        assert_eq!(decode(b"no record", Path::new("")), Placed::default());
    }

    /// A record without the mark cannot say that a file was new, so none counts as new.
    #[test]
    fn every_file_of_a_record_without_the_mark_counts_as_replaced() {
        let old = decode(
            br#"{"files": ["a.txt", "b.txt"], "renamed": []}"#,
            Path::new(""),
        );
        assert_eq!(old.files, ["a.txt", "b.txt"].map(PathBuf::from));
        assert_eq!(old.replaced, old.files);
    }

    #[test]
    fn many_renamed_entries_are_the_first_names() {
        let entries = ["a", "b", "c", "d"].map(renamed);
        assert_eq!(
            first_names(&entries[..2]),
            "a.txt → a (1).txt, b.txt → b (1).txt"
        );
        assert_eq!(
            first_names(&entries),
            "a.txt → a (1).txt, b.txt → b (1).txt, c.txt → c (1).txt, …"
        );
    }
}
