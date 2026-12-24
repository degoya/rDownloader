//! What of a folder is the package's, when another package has files in it too (RD-1650-04).
//!
//! A package alone in its folder is asked nothing here: everything in it counts as its own, as
//! ever. In a shared one the clean-up touches only what the package downloaded or unpacked, and
//! the plugin steps and the sort besides that what came into the folder while the pipeline ran and
//! is not known to be another package's: a step may have renamed the package's files.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rd_files::ClaimedFiles;

use crate::{Inner, upload_shared::is_working_name};

/// The files of a shared folder, by whose they are.
pub(crate) struct SharedFolder {
    /// What the package downloaded and what its archives brought.
    own: ClaimedFiles,
    others: ClaimedFiles,
}

impl SharedFolder {
    /// `None` when no other package has files in `directory`.
    pub(crate) async fn look(inner: &Inner, owner: &str, directory: &Path) -> Result<Option<Self>> {
        let id = package_id(owner)?;
        let database = &inner.database;
        let neighbours = database.packages_with_files_in(id, directory).await?;
        if neighbours.is_empty() {
            return Ok(None);
        }
        let mut own = database.finished_files(id, directory).await?;
        own.extend(database.unpacked_files(id, directory).await?);
        Ok(Some(Self {
            own: ClaimedFiles::new(own),
            others: ClaimedFiles::new(database.files_of_neighbours(&neighbours).await?),
        }))
    }

    /// The files other packages are known to have.
    pub(crate) fn of_others(&self) -> impl Iterator<Item = &PathBuf> {
        self.others.paths()
    }

    /// Whether the file at `path` is the package's and nobody else's. A name in its records can be
    /// another package's file by now; `false` as well when nobody can tell.
    pub(crate) async fn is_own(&self, path: &Path) -> bool {
        holds(&self.own, path, false).await && !self.is_anothers(path).await
    }

    pub(crate) async fn is_anothers(&self, path: &Path) -> bool {
        holds(&self.others, path, true).await
    }
}

/// The names of `there`, below `directory`, that a step may be offered. `before` is what the
/// folder held when the pipeline began.
pub(crate) async fn offered(
    inner: &Inner,
    owner: &str,
    directory: &Path,
    before: &[String],
    there: &[String],
) -> Result<Vec<String>> {
    let names: Vec<String> = there
        .iter()
        .filter(|name| !name.split('/').any(is_working_name))
        .cloned()
        .collect();
    let Some(shared) = SharedFolder::look(inner, owner, directory).await? else {
        return Ok(names);
    };
    let mut own = Vec::new();
    for name in names {
        let path = directory.join(&name);
        let came_since = !before.contains(&name);
        if shared.is_own(&path).await || (came_since && !shared.is_anothers(&path).await) {
            own.push(name);
        }
    }
    Ok(own)
}

pub(crate) fn package_id(owner: &str) -> Result<rd_core::PackageId> {
    owner.parse().context("owner is not a package id")
}

/// The answer of `files`, or `unknown` when a folder cannot be compared.
async fn holds(files: &ClaimedFiles, path: &Path, unknown: bool) -> bool {
    files.hold(path).await.unwrap_or_else(|error| {
        tracing::warn!(path = %path.display(), %error, "whose file this is cannot be told; it stays");
        unknown
    })
}
