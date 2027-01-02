//! Which other packages may have files in a folder (RD-1650-05): what whoever deletes in a
//! package's folder asks first; and which files are whose there (RD-1650-04).

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::Result;
use rd_core::{DownloadFile, DownloadKind, DownloadPackage, DownloadState, PackageId};

use crate::{Database, package_outputs_store::UNPACKS};

/// How long the folders of all packages are compared before the rest count as shared. A share that
/// does not answer would otherwise hold up the caller for as long as it is silent.
const PATIENCE: Duration = Duration::from_secs(30);

/// Another package that may have files in the folder that was asked about.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FolderNeighbour {
    pub package_id: PackageId,
    pub name: String,
    /// Its folder as its row names it, which can be another way to the same place.
    pub folder: PathBuf,
}

impl Database {
    /// The packages besides `package_id` whose folder is `folder`, lies inside it or around it,
    /// by where the paths lead and not by their text ([`rd_files::folders_overlap`]). The state of
    /// a package does not matter: a finished one has its files there too. A package whose move to
    /// another category is outstanding counts with every folder it may still have files in.
    ///
    /// A folder that is not there holds nothing and is left out. One that cannot be compared is
    /// answered as shared, so a caller that deletes nothing then loses nothing.
    ///
    /// # Errors
    ///
    /// When the packages cannot be read.
    pub async fn folder_neighbours(
        &self,
        package_id: PackageId,
        folder: &Path,
    ) -> Result<Vec<FolderNeighbour>> {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        let mut answers = HashMap::new();
        let mut neighbours = Vec::new();
        // In this order: a category changed in between leaves the old folder in one of the answers.
        let packages = self.list_packages().await?;
        let moving = self.packages_with_outstanding_move().await?;
        for package in packages {
            if package.id == package_id {
                continue;
            }
            let moves = moving.contains(&package.id);
            for other in self.folders_of(&package, moves).await? {
                let shared = match answers.get(&other) {
                    Some(shared) => *shared,
                    None => {
                        let shared = may_overlap(folder, &other, deadline).await;
                        answers.insert(other.clone(), shared);
                        shared
                    }
                };
                if shared {
                    neighbours.push(FolderNeighbour {
                        package_id: package.id,
                        name: package.name,
                        folder: other,
                    });
                    break;
                }
            }
        }
        Ok(neighbours)
    }

    /// The folder of one package and, while it `moves`, every other one it may have files in.
    async fn folders_of(&self, package: &DownloadPackage, moves: bool) -> Result<Vec<PathBuf>> {
        let mut folders = vec![package.destination.clone()];
        if moves {
            folders.extend(self.package_previous_destination(package.id).await?);
            folders.extend(self.package_move_targets(package.id).await?);
        }
        folders.retain(|folder| !folder.is_empty());
        Ok(folders.into_iter().map(PathBuf::from).collect())
    }

    /// The folders of every package besides `package_id`, each once and as their rows name them,
    /// with those of a move that is outstanding (RD-1660-11).
    ///
    /// # Errors
    ///
    /// When the packages cannot be read.
    pub async fn folders_of_others(&self, package_id: PackageId) -> Result<Vec<PathBuf>> {
        // In this order, as for the neighbours.
        let packages = self.list_packages().await?;
        let moving = self.packages_with_outstanding_move().await?;
        let mut folders = HashSet::new();
        for package in packages {
            if package.id != package_id {
                let moves = moving.contains(&package.id);
                folders.extend(self.folders_of(&package, moves).await?);
            }
        }
        Ok(folders.into_iter().collect())
    }

    /// The [`Self::folder_neighbours`] without those whose folder is around `folder` and that have
    /// no known file in it: a package that downloads to the folder of its category is a neighbour
    /// of every package of that category, and has nothing in theirs.
    ///
    /// # Errors
    ///
    /// When the packages or their files cannot be read.
    pub async fn packages_with_files_in(
        &self,
        package_id: PackageId,
        folder: &Path,
    ) -> Result<Vec<FolderNeighbour>> {
        let neighbours = self.folder_neighbours(package_id, folder).await?;
        if neighbours.is_empty() {
            return Ok(neighbours);
        }
        let here = rd_files::resolved_folder(folder).await;
        let mut with_files = Vec::new();
        for neighbour in neighbours {
            let there = rd_files::resolved_folder(&neighbour.folder).await;
            let around = there != here && here.starts_with(&there);
            if !around || self.has_file_in(&neighbour, &here).await? {
                with_files.push(neighbour);
            }
        }
        Ok(with_files)
    }

    /// Whether a known file of `neighbour` lies in `here`, which has its links resolved.
    async fn has_file_in(&self, neighbour: &FolderNeighbour, here: &Path) -> Result<bool> {
        let files = self
            .files_of_neighbours(std::slice::from_ref(neighbour))
            .await?;
        let folders: HashSet<&Path> = files.iter().filter_map(|file| file.parent()).collect();
        for folder in folders {
            if rd_files::resolved_folder(folder).await.starts_with(here) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The files `neighbours` are known to have, absolute: the finished ones of their downloads and
    /// what their archives brought.
    ///
    /// # Errors
    ///
    /// When they cannot be read.
    pub async fn files_of_neighbours(
        &self,
        neighbours: &[FolderNeighbour],
    ) -> Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        for neighbour in neighbours {
            files.extend(
                self.finished_files(neighbour.package_id, &neighbour.folder)
                    .await?,
            );
            let unpacked = self
                .package_reset_plan(neighbour.package_id)
                .await?
                .unpack_outputs;
            // A folder two packages unpacked into is neither's; the files in it are recorded.
            files.extend(
                unpacked
                    .into_iter()
                    .filter(|path| !path.ends_with('/'))
                    .map(PathBuf::from),
            );
            // Those that replaced a file as well, which the reset leaves and does not list.
            files.extend(
                self.unpacked_files(neighbour.package_id, &neighbour.folder)
                    .await?,
            );
        }
        Ok(files)
    }

    /// Every file the package's archives put into `folder` or a folder in it, new or in the place
    /// of another, as their steps recorded it before the first was moved. One that was deleted
    /// since is among them.
    ///
    /// # Errors
    ///
    /// When the steps cannot be read.
    pub async fn unpacked_files(
        &self,
        package_id: PackageId,
        folder: &Path,
    ) -> Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        for step in self.list_postprocess_steps(&package_id.to_string()).await? {
            let Some(record) = step.checkpoint.filter(|_| UNPACKS.contains(&step.kind)) else {
                continue;
            };
            // `rd_extract` writes it (`unpack_place::encode`); one that cannot be read says nothing.
            let record: serde_json::Value = serde_json::from_slice(&record).unwrap_or_default();
            let names = record["files"].as_array().into_iter().flatten();
            files.extend(names.filter_map(|name| {
                // Component by component, so the path has the separators the platform writes.
                let name = Path::new(name.as_str()?).components();
                Some(folder.components().chain(name).collect::<PathBuf>())
            }));
        }
        Ok(files)
    }

    /// The files the package's downloads have in `folder`: the rows that are finished or about to
    /// be, and for a torrent the files it was told to fetch.
    ///
    /// # Errors
    ///
    /// When they cannot be read.
    pub async fn finished_files(
        &self,
        package_id: PackageId,
        folder: &Path,
    ) -> Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        for row in self.downloads_for_package(package_id).await? {
            if !has_its_file(row.state) {
                continue;
            }
            files.extend(
                self.names_of(&row)
                    .await?
                    .into_iter()
                    .map(|name| folder.join(name)),
            );
        }
        Ok(files)
    }

    /// Every file a torrent of `neighbours` was told to fetch, finished or not: the engine writes
    /// them under their final names from the first piece on, so an unfinished one has its files
    /// already, which [`Self::files_of_neighbours`] does not count (RD-1780-01).
    ///
    /// # Errors
    ///
    /// When the rows cannot be read.
    pub async fn torrent_files_of_neighbours(
        &self,
        neighbours: &[FolderNeighbour],
    ) -> Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        for neighbour in neighbours {
            for row in self.downloads_for_package(neighbour.package_id).await? {
                if row.kind == DownloadKind::Torrent {
                    let names = self.names_of(&row).await?;
                    files.extend(names.into_iter().map(|name| neighbour.folder.join(name)));
                }
            }
        }
        Ok(files)
    }

    /// The files of one row below its package folder; a name that would leave it is none.
    async fn names_of(&self, row: &DownloadFile) -> Result<Vec<PathBuf>> {
        let parts = |name: &str| name.split('/').map(str::to_owned).collect::<Vec<_>>();
        if row.kind != DownloadKind::Torrent {
            return Ok(rd_files::relative_path(&parts(&row.file_name))
                .into_iter()
                .collect());
        }
        let state = self.download_torrent_state(row.id).await?;
        let Some((metadata, plan)) = state
            .as_ref()
            .and_then(|state| Some((state.metadata.as_ref()?, &state.plan)))
        else {
            return Ok(Vec::new());
        };
        Ok(rd_core::resolve_plan(metadata, plan)
            .files
            .iter()
            .filter(|file| file.included)
            .filter_map(|file| rd_files::relative_path(&file.path))
            .collect())
    }
}

/// Whether what lies under the row's name is the row's own file. A row that is still loading, or
/// was skipped or failed, can carry the name of somebody else's.
const fn has_its_file(state: DownloadState) -> bool {
    matches!(
        state,
        DownloadState::Verifying
            | DownloadState::Repairing
            | DownloadState::Extracting
            | DownloadState::Seeding
            | DownloadState::Completed
    )
}

/// `true` as well when nobody can tell.
async fn may_overlap(folder: &Path, other: &Path, deadline: tokio::time::Instant) -> bool {
    if tokio::time::Instant::now() >= deadline {
        return true;
    }
    match tokio::time::timeout_at(deadline, rd_files::folders_overlap(folder, other)).await {
        Ok(Ok(shared)) => shared,
        Ok(Err(error)) => {
            tracing::warn!(
                folder = %folder.display(),
                other = %other.display(),
                %error,
                "two package folders could not be compared and count as one"
            );
            true
        }
        Err(_) => {
            tracing::warn!(
                folder = %folder.display(),
                other = %other.display(),
                "a package folder did not answer; it and the ones after it count as shared"
            );
            true
        }
    }
}
