//! The unpack phase of a package's pipeline: the archive sets, then (for a package that
//! unpacks recursively) the archives found inside them.

use std::collections::HashSet;
use std::path::PathBuf;

use anyhow::Result;
use rd_core::PostprocessStep;
use rd_postprocess::{ArchiveSet, group_archive_sets};

use super::ArchiveTools;
use crate::{
    cleanup_job,
    package_job::Run,
    par2_job, settings,
    shared_folder::SharedFolder,
    unpack_job::{self, UnpackEnd},
};

/// Unpacks the package's archive sets, and what they turn out to contain when the package
/// unpacks recursively.
///
/// `adopt_direct`: a set unpacked while the package downloaded is moved into place instead of
/// being unpacked again (RD-1100-07).
pub(crate) async fn unpack(
    run: &Run<'_>,
    steps: &[PostprocessStep],
    tools: &ArchiveTools,
    adopt_direct: bool,
) -> Result<UnpackEnd> {
    let inner = run.inner;
    let rar_choice = &tools.rar_choice;
    let target = if run.chosen.unpack_to_subfolder {
        unpack_job::UnpackTarget::OwnFolder
    } else {
        unpack_job::UnpackTarget::Package
    };
    // What another package has in the folder keeps its name: content of that name gets another one.
    let shared = SharedFolder::look(inner, &run.owner, &run.directory).await?;
    let of_others = shared.iter().flat_map(SharedFolder::of_others).cloned();
    // An archive that waits for its program keeps the package's others with it: the PAR2 files know
    // them all, and a later run finds the package as it came (RD-1650-25).
    let waiting = rar_choice.is_missing() && run.sets.iter().any(unpack_job::needs_tool);
    let context = unpack_job::UnpackContext {
        owner: &run.owner,
        directory: &run.directory,
        downloads: &run.downloads,
        candidates: &tools.candidates,
        limits: settings::archive_limits(&run.settings),
        rar_tool: rar_choice.tool.clone(),
        rar_conflict: rar_choice.conflict.clone(),
        rar_outdated: rar_choice.outdated.clone(),
        delete_volumes: run.chosen.level.deletes() && !waiting,
        nested: false,
        needed: volumes(&run.sets)
            .chain(par2_job::set_files(&run.files))
            .chain(of_others)
            .collect(),
        trigger: run.trigger,
        target,
        direct: if adopt_direct {
            run.direct.as_slice()
        } else {
            &[]
        },
        unsynced: &run.unsynced,
    };
    let mut end = unpack_job::run(inner, &context, steps, &run.sets).await?;
    // Never for torrents (see `PackageSettings::recursive_unpack`).
    if run.chosen.recursive_unpack && end <= UnpackEnd::NotUnpacked {
        end = end.max(unpack_nested(run, &context, steps, shared.as_ref()).await?);
    }
    Ok(end)
}

/// Passes of nested extraction after the initial one; caps zip-bomb style chains.
const MAX_RECURSIVE_UNPACK_DEPTH: usize = 3;

/// Extracts archives found inside just-extracted archives, looking at what the package's archives
/// brought after every pass. Any other archive in the folder is another package's or a person's,
/// and stays as it is (RD-1650-04). A run that takes up a stopped one finds them in the same records,
/// also when the outer archive is gone (RD-1650-31); one that was opened then is skipped by its step.
///
/// An inner archive is unpacked beside itself, into the folder it lies in; with a folder per
/// archive it stays inside the folder its outer one went into.
/// Inner archives are intermediates and are always deleted after a successful extraction,
/// independent of the package's delete level. Note the `ArchiveLimits` apply per extraction,
/// so the effective ceiling multiplies with the depth cap.
async fn unpack_nested(
    run: &Run<'_>,
    outer: &unpack_job::UnpackContext<'_>,
    steps: &[rd_core::PostprocessStep],
    shared: Option<&SharedFolder>,
) -> Result<UnpackEnd> {
    let (inner, initial_sets) = (run.inner, &run.sets);
    // The first volume identifies a set; every initial set is already handled
    // (extracted, skipped or failed), so only genuinely new sets run.
    let mut visited: HashSet<PathBuf> = initial_sets
        .iter()
        .map(|set| set.first().to_path_buf())
        .collect();
    let mut context = unpack_job::UnpackContext {
        owner: outer.owner,
        directory: outer.directory,
        downloads: outer.downloads,
        candidates: outer.candidates,
        limits: outer.limits,
        rar_tool: outer.rar_tool.clone(),
        rar_conflict: outer.rar_conflict.clone(),
        rar_outdated: outer.rar_outdated.clone(),
        delete_volumes: true,
        nested: true,
        needed: outer.needed.clone(),
        trigger: outer.trigger,
        // Nothing nested was unpacked while downloading.
        direct: &[],
        target: match outer.target {
            unpack_job::UnpackTarget::Package | unpack_job::UnpackTarget::BesideItself => {
                unpack_job::UnpackTarget::BesideItself
            }
            unpack_job::UnpackTarget::OwnFolder | unpack_job::UnpackTarget::EnclosingFolder => {
                unpack_job::UnpackTarget::EnclosingFolder
            }
        },
        unsynced: outer.unsynced,
    };
    let mut end = UnpackEnd::Done;
    for _ in 0..MAX_RECURSIVE_UNPACK_DEPTH {
        // The package's own volumes too: a set can be complete only with one of them.
        let mut files: Vec<PathBuf> = volumes(initial_sets).collect();
        let unpacked = inner
            .database
            .unpacked_files(run.package_id, outer.directory)
            .await?;
        for file in unpacked {
            // A recorded name can be another package's file by now.
            let anothers = match shared {
                Some(shared) => shared.is_anothers(&file).await,
                None => false,
            };
            if !anothers {
                files.push(file);
            }
        }
        files.sort();
        files.dedup();
        let rules = run.chosen.rules.clone();
        // The sizes are file system calls, kept off the async workers.
        let files = tokio::task::spawn_blocking(move || present(files, &rules)).await?;
        let new_sets: Vec<rd_postprocess::ArchiveSet> = group_archive_sets(&files)
            .into_iter()
            .filter(|set| !visited.contains(set.first()))
            .collect();
        if new_sets.is_empty() {
            break;
        }
        for set in &new_sets {
            visited.insert(set.first().to_path_buf());
        }
        context.needed.extend(volumes(&new_sets));
        end = end.max(unpack_job::run(inner, &context, steps, &new_sets).await?);
        if end > UnpackEnd::NotUnpacked {
            break;
        }
    }
    Ok(end)
}

fn volumes(sets: &[ArchiveSet]) -> impl Iterator<Item = PathBuf> {
    sets.iter().flat_map(|set| set.volumes.iter().cloned())
}

/// Those of `files` that are there and no sample. A link is none: it leads to somebody else's file.
fn present(mut files: Vec<PathBuf>, rules: &cleanup_job::CleanupRules) -> Vec<PathBuf> {
    files.retain(|path| {
        std::fs::symlink_metadata(path)
            .is_ok_and(|meta| meta.is_file() && !rules.is_sample(path, meta.len()))
    });
    files
}
