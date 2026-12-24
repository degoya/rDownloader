//! The user's own scripts and the archive password list of an unpacked copy (RD-1650-19).
//!
//! A restore puts them into the data directory and nowhere else, wherever the backup's machine had
//! them: the switch is a rename there, it can be undone, and no archive can name a folder it wants
//! written to. When the copy's settings name another place, that setting is emptied, so the restored
//! service uses what the restore brought; the place itself is not touched. The report says so, says
//! what is here already and makes way, and what stays because the backup has none.

use rd_db::restore_copy::CopyColumn;

use super::*;

/// The stored settings documents, by their key.
const SETTINGS: CopyColumn = CopyColumn {
    table: "settings",
    column: "value_json",
    key: "key",
};

/// The settings field that names each of [`cutover::USER_FILES`].
const FIELDS: [&str; 2] = ["scripts_directory", "passwords_file"];

/// Adds what the copy's settings need and says what the restore does with the files.
pub(super) async fn settle(
    layout: &Layout,
    copy: &Path,
    manifest: &rd_backup::Manifest,
    updates: &mut Vec<CopyUpdate>,
    findings: &mut Findings,
) -> Result<(), ApiError> {
    let mut document = settings_of(copy).await?;
    let mut emptied = false;
    let (mut moved, mut kept, mut absent) = (Vec::new(), Vec::new(), Vec::new());
    for (name, field) in cutover::USER_FILES.into_iter().zip(FIELDS) {
        let here = layout.data().join(name);
        let brings = manifest
            .parts
            .iter()
            .any(|part| part.name.split('/').next() == Some(name));
        if !brings {
            if holds_something(&here).await {
                absent.push(here.display().to_string());
            }
            continue;
        }
        if holds_something(&here).await {
            kept.push(here.display().to_string());
        }
        if let Some(stored) = document.as_mut().and_then(|value| value.get_mut(field))
            && let Some(named) = stored.as_str()
        {
            if Path::new(named) != here {
                moved.push(format!("{field}: {named}"));
            }
            *stored = serde_json::Value::Null;
            emptied = true;
        }
    }
    if let Some(document) = document.filter(|_| emptied) {
        updates.push(CopyUpdate {
            column: SETTINGS,
            key: rd_db::SERVICE_SETTINGS_KEY.to_owned(),
            value: Some(document.to_string()),
        });
    }
    findings.warn("backup.restore_user_files_moved", moved.len(), moved);
    findings.warn("backup.restore_user_files_kept", kept.len(), kept);
    findings.warn("backup.restore_user_files_absent", absent.len(), absent);
    Ok(())
}

/// The copy's service settings, when it has stored any.
async fn settings_of(copy: &Path) -> Result<Option<serde_json::Value>, ApiError> {
    let cells = restore_copy::read_cells(copy, &[SETTINGS]).await?;
    cells
        .into_iter()
        .flatten()
        .find(|cell| cell.key == rd_db::SERVICE_SETTINGS_KEY)
        .map(|cell| serde_json::from_str(&cell.value))
        .transpose()
        .map_err(|error: serde_json::Error| {
            ApiError::unprocessable("backup.restore_settings_unreadable", error.to_string())
        })
}

/// Whether there is a file, or a folder with something in it.
async fn holds_something(path: &Path) -> bool {
    match tokio::fs::read_dir(path).await {
        Ok(mut entries) => matches!(entries.next_entry().await, Ok(Some(_))),
        Err(_) => tokio::fs::symlink_metadata(path).await.is_ok(),
    }
}
