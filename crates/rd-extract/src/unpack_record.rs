//! What an unpack put into its folder (RD-1390-07), recorded so a full package reset deletes
//! exactly that and never an entry of somebody else in a shared folder.
//!
//! The record is what the merge moved, file by file, and the folders it created (RD-1650-04). It
//! is not the difference of the folder before and after, which also holds what another package or
//! a person put there meanwhile. A file that was there before and was only replaced is not in it, so
//! the reset leaves it; the package's own output of an earlier run is. A folder ends in `/`: it is
//! removed only once it is empty.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use rd_postprocess::Placed;

/// Adds what a set `placed` in `destination` to the package's record; a failure is logged, never
/// the unpack's. `own_folder`: `destination` may have been made for the set.
pub(crate) async fn store(
    inner: &crate::Inner,
    owner: &str,
    directory: &Path,
    destination: &Path,
    own_folder: bool,
    placed: &Placed,
) {
    let Ok(package_id) = owner.parse::<rd_core::PackageId>() else {
        tracing::warn!(%owner, "unpacked entries were not recorded: the owner is no package");
        return;
    };
    let path = |path: &Path| crate::steps::path_string(path).ok();
    let own_folder = (own_folder && destination != directory).then_some(destination.to_path_buf());
    let folders = placed.folders.iter().map(|folder| destination.join(folder));
    let replaced: HashSet<&PathBuf> = placed.replaced.iter().collect();
    let paths: Vec<String> = own_folder
        .into_iter()
        .chain(folders)
        .filter_map(|folder| Some(format!("{}/", path(&folder)?)))
        .chain(
            placed
                .files
                .iter()
                .filter(|file| !replaced.contains(file))
                .filter_map(|file| path(&destination.join(file))),
        )
        .collect();
    if let Err(error) = inner
        .database
        .record_package_outputs(package_id, paths)
        .await
    {
        tracing::warn!(%owner, error = %format!("{error:#}"), "unpacked entries were not recorded");
    }
}

#[cfg(test)]
mod tests {
    use rd_postprocess::Placed;

    use crate::{
        tests::{extraction_inner, run_extraction, seed_completed_file, zip_bytes},
        upload_shared_tests::add_package,
    };

    /// An unpack into a shared folder records what it put there, never the file somebody else
    /// left beside the archive.
    #[tokio::test]
    async fn an_unpack_records_its_entries_on_the_package() {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = rd_db::Database::open(temp.path().join("extract.sqlite"))
            .await
            .expect("database");
        let destination = temp.path().join("dl");
        std::fs::create_dir_all(&destination).expect("destination");
        std::fs::write(destination.join("theirs.txt"), b"someone else's").expect("foreign");
        let package = add_package(&database, "archives", &destination).await;
        std::fs::write(destination.join("Film.zip"), zip_bytes("film.mkv", b"film"))
            .expect("archive");
        seed_completed_file(&database, package, "Film.zip").await;

        run_extraction(&database, temp.path(), package).await;

        let plan = database.package_reset_plan(package).await.expect("plan");
        assert_eq!(
            plan.unpack_outputs,
            vec![destination.join("film.mkv").to_string_lossy().into_owned()]
        );
        assert_eq!(
            plan.unpack_folders,
            vec![destination.to_string_lossy().into_owned()]
        );
    }

    #[tokio::test]
    async fn a_folder_of_its_own_and_the_folders_in_it_end_in_a_separator() {
        let temp = tempfile::tempdir().expect("tempdir");
        let database = rd_db::Database::open(temp.path().join("extract.sqlite"))
            .await
            .expect("database");
        let directory = temp.path().join("dl");
        let package = add_package(&database, "archives", &directory).await;
        let placed = Placed {
            files: vec!["film.mkv".into()],
            folders: vec!["Extras".into()],
            ..Placed::default()
        };
        let own = directory.join("Film");

        super::store(
            &extraction_inner(&database, temp.path()),
            &package.to_string(),
            &directory,
            &own,
            true,
            &placed,
        )
        .await;

        let shown = |path: std::path::PathBuf| path.to_string_lossy().into_owned();
        let mut expected = vec![
            format!("{}/", shown(own.clone())),
            format!("{}/", shown(own.join("Extras"))),
            shown(own.join("film.mkv")),
        ];
        expected.sort();
        let plan = database.package_reset_plan(package).await.expect("plan");
        assert_eq!(plan.unpack_outputs, expected);
    }
}
