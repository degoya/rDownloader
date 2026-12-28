//! Hot folders of a copy that watch one folder here (RD-1720-03): two spellings of it, or two
//! folders a mapping brings together. As in a settings import the first by name stays, every later
//! one is left out and named; the backup is never refused for it.

use std::collections::{BTreeSet, HashSet};

use super::*;

/// Takes the later hot folders of a place out of the copy, and out of `updates`; how many.
pub(super) async fn leave_out(
    copy: &Path,
    updates: &mut Vec<CopyUpdate>,
    findings: &mut Findings,
    reach: Reach,
) -> Result<u64, ApiError> {
    let mut folders = restore_copy::watched_folders(copy).await?;
    for folder in &mut folders {
        let moved = updates.iter().find(|update| {
            update.column.table == "hotfolders"
                && update.column.column == "path"
                && update.key == folder.rowid
        });
        if let Some(path) = moved.and_then(|update| update.value.clone()) {
            folder.path = path;
        }
    }
    folders.retain(|folder| native(&folder.path));
    // A watched folder may lie on a share that answers slowly.
    let repeated = tokio::task::spawn_blocking(move || {
        let mut watched = HashSet::new();
        folders.retain(|folder| {
            !watched.insert(if reach.allows(&folder.path) {
                rd_files::resolved_place(Path::new(&folder.path))
            } else {
                // Not to be looked at: only the same spelling is the same folder.
                PathBuf::from(folder.path.to_lowercase().replace('/', "\\"))
            })
        });
        folders
    })
    .await
    .map_err(anyhow::Error::from)?;
    if repeated.is_empty() {
        return Ok(0);
    }
    let rows: BTreeSet<String> = repeated.iter().map(|folder| folder.rowid.clone()).collect();
    restore_copy::delete_hotfolders(copy, &rows).await?;
    updates.retain(|update| update.column.table != "hotfolders" || !rows.contains(&update.key));
    findings.warn(
        "backup.restore_hotfolder_repeated",
        repeated.len(),
        repeated
            .iter()
            .map(|folder| format!("{}: {}", folder.name, folder.path))
            .collect(),
    );
    Ok(repeated.len() as u64)
}
