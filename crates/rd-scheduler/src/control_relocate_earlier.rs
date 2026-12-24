//! What an earlier, stopped pass of a package move left where the unpacked rest goes (RD-1660-10).

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use anyhow::Result;
use rd_core::PackageId;
use rd_files::{ClaimedFiles, PlacedCopy, numbered_file_names, sanitize_file_name};

use crate::{SchedulerHandle, promised::Own};

impl SchedulerHandle {
    /// The copy of the file or folder `from` that an earlier pass made in `to`: under `name`, or
    /// under a number behind it when `name` was a stranger's then. `None` in any doubt; both stay
    /// then and `from` is copied beside.
    ///
    /// `used` holds what this pass has put there or found already: one copy stands for one
    /// original.
    pub(super) async fn earlier_copy(
        &self,
        package_id: PackageId,
        from: &Path,
        to: &Path,
        name: &str,
        used: &HashSet<PathBuf>,
    ) -> Option<(PathBuf, PlacedCopy)> {
        let names =
            std::iter::once(name.to_owned()).chain(numbered_file_names(&sanitize_file_name(name)));
        for (number, name) in names.enumerate() {
            let candidate = to.join(&name);
            if tokio::fs::symlink_metadata(&candidate).await.is_err() {
                // The stranger's file can be gone by now; behind a free number nothing follows.
                if number == 0 {
                    continue;
                }
                return None;
            }
            if used.contains(&candidate) {
                continue;
            }
            let found = async {
                let Some(placed) = rd_files::earlier_copy(from, &candidate).await? else {
                    return anyhow::Ok(None);
                };
                let free = self.is_nobody_elses(package_id, to, &candidate, &name);
                Ok(free.await?.then_some(placed))
            };
            match found.await {
                Ok(Some(placed)) => return Some((candidate, placed)),
                Ok(None) => {}
                Err(error) => tracing::warn!(
                    path = %candidate.display(),
                    %error,
                    "whether this is the copy of a stopped move cannot be told; it stays"
                ),
            }
        }
        None
    }

    /// Whether nobody besides the package's own unpack has a claim to `path`, which is `name` in
    /// `to`: no row, no other package with files there, no video on its way to the name.
    async fn is_nobody_elses(
        &self,
        package_id: PackageId,
        to: &Path,
        path: &Path,
        name: &str,
    ) -> Result<bool> {
        let promised = self.promised_names(to, Own::Package(package_id)).await?;
        if promised.holds(name) || self.owned_by_another(path, None).await? {
            return Ok(false);
        }
        if tokio::fs::metadata(path).await?.is_dir() {
            let others = self
                .database
                .packages_with_files_in(package_id, path)
                .await?;
            if !others.is_empty() {
                return Ok(false);
            }
        }
        let others = self.database.packages_with_files_in(package_id, to).await?;
        let files = self.database.files_of_neighbours(&others).await?;
        Ok(!ClaimedFiles::new(files).hold(path).await?)
    }
}
