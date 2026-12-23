//! The names and the archive password of a new queue package (RD-1640-03).
//!
//! A name may carry the password as a `{{password}}` marker. It is taken off here, before the
//! package's folder is named, for every way into the queue: a direct link, a torrent, the
//! LinkGrabber and an automation. A password given for the package wins over one in a name.

use anyhow::Result;
use rd_core::{DownloadKind, PackageId};
use rd_db::{Database, PackageChange};

use crate::enqueue::{FileSpec, PackageSpec, roll_back_partial_package};

/// Takes the markers off the package's name and its files', and gives the first password found
/// to the package when it has none; one that gives way is logged, without its value. A magnet's
/// own name is read for it and its address left as it is. The title a video or a gallery is
/// named after is no release name and stays as it is.
pub(crate) fn split_names(spec: &mut PackageSpec, files: &mut [FileSpec]) {
    let (name, found) = rd_files::split_package_name(&spec.name);
    let mut kept = spec.password.take().filter(|value| !value.is_empty());
    let mut unused = usize::from(give_way(&mut kept, found));
    for file in files.iter_mut() {
        if matches!(
            file.kind,
            DownloadKind::Media | DownloadKind::Record | DownloadKind::Gallery
        ) {
            continue;
        }
        let (file_name, password) = rd_files::split_file_name(&file.file_name);
        file.file_name = file_name;
        let password = password.or_else(|| {
            rd_files::split_magnet_name(file.source.as_str()).map(|(_, password)| password)
        });
        unused += usize::from(give_way(&mut kept, password));
    }
    spec.name = name.unwrap_or_else(|| {
        files.first().map_or_else(
            || "package".to_owned(),
            |file| rd_files::package_name_from_file_name(&file.file_name),
        )
    });
    spec.password = kept;
    if unused > 0 {
        tracing::warn!(package = %spec.name, unused, "archive passwords in the names of a package's files are not used: the package has another one");
    }
}

/// Makes `found` the password when there is none yet; whether it had to give way to another.
fn give_way(kept: &mut Option<String>, found: Option<String>) -> bool {
    let Some(found) = found else {
        return false;
    };
    match kept {
        Some(kept) => *kept != found,
        None => {
            *kept = Some(found);
            false
        }
    }
}

/// The same for a direct link: its package's name, its file's name and the password in them.
pub(crate) fn split_single(package: &str, file: &str) -> (String, String, Option<String>) {
    let (package, stated) = rd_files::split_package_name(package);
    let (file, named) = rd_files::split_file_name(file);
    let package = package.unwrap_or_else(|| rd_files::package_name_from_file_name(&file));
    (package, file, stated.or(named))
}

/// Puts a new package's password away before its first file is written; a failure removes the
/// package row, as a failure at that first file does.
pub(crate) async fn store_password(
    database: &Database,
    package_id: PackageId,
    password: Option<String>,
) -> Result<()> {
    if password.is_none() {
        return Ok(());
    }
    let change = PackageChange {
        password: Some(password),
        ..PackageChange::default()
    };
    if let Err(error) = database.update_packages(vec![package_id], change).await {
        roll_back_partial_package(database, package_id, &[]).await;
        return Err(error.context("package password could not be stored"));
    }
    Ok(())
}
