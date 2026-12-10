//! Which download-list packages and files an export takes (RD-1560-22).

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use rd_core::{DownloadFile, DownloadPackage, PackageId};

use crate::{ApiError, AppState, dto::PackageExportRequest};

/// A download-list package of the export and the files to take from it.
pub(super) struct Selected {
    pub(super) id: PackageId,
    /// The package, its password revealed, when the whole list was read for `all`.
    pub(super) package: Option<DownloadPackage>,
    pub(super) files: Files,
}

pub(super) enum Files {
    /// Every file of the package: read already with the list, or still to be read.
    Every(Option<Vec<DownloadFile>>),
    /// Only the files named.
    Only(Vec<DownloadFile>),
}

/// Download-list packages in the order they were named, each with the files to take.
///
/// `all` reads the packages and the downloads once and groups them, so the export of every
/// package costs the same few reads however many there are (RD-1560-22); a package or a
/// download named by id is one read each, and the request holds at most 500 of each.
pub(super) async fn queue_selection(
    state: &AppState,
    request: &PackageExportRequest,
) -> Result<Vec<Selected>, ApiError> {
    let mut selection: Vec<Selected> = Vec::new();
    let mut index: HashMap<PackageId, usize> = HashMap::new();
    if request.all {
        let mut files: HashMap<PackageId, Vec<DownloadFile>> = HashMap::new();
        for file in state.database.list_downloads().await? {
            files.entry(file.package_id).or_default().push(file);
        }
        for package in state.database.list_packages_with_passwords().await? {
            index.insert(package.id, selection.len());
            selection.push(Selected {
                id: package.id,
                files: Files::Every(Some(files.remove(&package.id).unwrap_or_default())),
                package: Some(package),
            });
        }
    }
    for &id in &request.package_ids {
        if let Entry::Vacant(slot) = index.entry(id) {
            slot.insert(selection.len());
            selection.push(Selected {
                id,
                package: None,
                files: Files::Every(None),
            });
        }
    }
    let mut named: HashSet<rd_core::DownloadId> = HashSet::new();
    for &id in &request.download_ids {
        let file = state
            .database
            .get_download(id)
            .await?
            .ok_or_else(crate::error_codes::download_not_found)?;
        if !named.insert(file.id) {
            continue;
        }
        match index
            .get(&file.package_id)
            .map(|&at| &mut selection[at].files)
        {
            // The whole package is exported already.
            Some(Files::Every(_)) => {}
            // This file joins the others of its package.
            Some(Files::Only(files)) => files.push(file),
            None => {
                index.insert(file.package_id, selection.len());
                selection.push(Selected {
                    id: file.package_id,
                    package: None,
                    files: Files::Only(vec![file]),
                });
            }
        }
    }
    Ok(selection)
}
