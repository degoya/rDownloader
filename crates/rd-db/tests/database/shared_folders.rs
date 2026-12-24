//! RD-1650-05: which other packages may have files in a folder; RD-1650-04: which files are theirs.

use std::path::Path;

use rd_core::{DownloadPriority, PackageId, PackageState, PostprocessKind, PostprocessState};
use rd_db::{Database, NewPackage};

async fn package(database: &Database, name: &str, folder: &Path) -> PackageId {
    database
        .create_package(NewPackage {
            id: PackageId::new(),
            name: name.to_owned(),
            destination: folder.to_string_lossy().into_owned(),
            category_id: None,
            priority: Some(DownloadPriority::Normal),
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        })
        .await
        .expect("package")
        .id
}

async fn open(directory: &Path) -> Database {
    Database::open(directory.join("shared.sqlite"))
        .await
        .expect("database")
}

/// The names of the packages that share `folder` with `asking`, sorted.
async fn sharing(database: &Database, asking: PackageId, folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = database
        .folder_neighbours(asking, folder)
        .await
        .expect("asked")
        .into_iter()
        .map(|neighbour| neighbour.name)
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn a_package_alone_in_its_folder_shares_it_with_nobody() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = open(temp.path()).await;
    let folder = temp.path().join("Release");
    for name in ["Release", "Release 2"] {
        std::fs::create_dir(temp.path().join(name)).expect("folder");
    }
    let asking = package(&database, "asking", &folder).await;
    package(&database, "beside", &temp.path().join("Release 2")).await;
    package(&database, "not there", &temp.path().join("Missing")).await;
    package(&database, "without a folder", Path::new("")).await;
    assert!(sharing(&database, asking, &folder).await.is_empty());
}

#[tokio::test]
async fn every_package_in_inside_or_around_the_folder_counts_in_any_state() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = open(temp.path()).await;
    let category = temp.path().join("Films");
    let folder = category.join("Release");
    std::fs::create_dir_all(folder.join("Extras")).expect("folders");
    let asking = package(&database, "asking", &folder).await;
    package(&database, "same", &folder).await;
    let finished = package(&database, "finished", &category.join(".").join("Release")).await;
    database
        .set_package_state(finished, PackageState::Completed, None, None, None)
        .await
        .expect("state");
    package(&database, "inside", &folder.join("Extras")).await;
    package(&database, "around", &category).await;
    assert_eq!(
        sharing(&database, asking, &folder).await,
        ["around", "finished", "inside", "same"]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_folder_named_through_a_link_is_the_same_folder() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = open(temp.path()).await;
    let folder = temp.path().join("Films").join("Release");
    std::fs::create_dir_all(&folder).expect("folder");
    let way = temp.path().join("way");
    std::os::unix::fs::symlink(temp.path().join("Films"), &way).expect("link");
    let asking = package(&database, "asking", &folder).await;
    let linked = package(&database, "linked", &way.join("Release")).await;
    assert_eq!(sharing(&database, asking, &folder).await, ["linked"]);
    assert_eq!(
        sharing(&database, linked, &way.join("Release")).await,
        ["asking"]
    );
}

/// Until its move to the new category is over, a package can have files in every folder on the way.
#[tokio::test]
async fn a_package_that_is_still_to_be_moved_counts_where_its_files_are() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = open(temp.path()).await;
    let folders = ["Old", "Between", "New"].map(|name| temp.path().join(name));
    for folder in &folders {
        std::fs::create_dir(folder).expect("folder");
    }
    let [old, between, new] = &folders;
    let asking = package(&database, "asking", &temp.path().join("Own")).await;
    let moving = package(&database, "moving", old).await;
    database
        .rename_package_directory(
            moving,
            "moving".to_owned(),
            new.to_string_lossy().into_owned(),
        )
        .await
        .expect("renamed");
    database
        .record_package_move_target(moving, between.to_string_lossy().into_owned())
        .await
        .expect("recorded");
    for folder in &folders {
        assert_eq!(
            sharing(&database, asking, folder).await,
            ["moving"],
            "{}",
            folder.display()
        );
    }
}

/// The names of the packages that have files in `folder`, sorted.
async fn with_files(database: &Database, asking: PackageId, folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = database
        .packages_with_files_in(asking, folder)
        .await
        .expect("asked")
        .into_iter()
        .map(|neighbour| neighbour.name)
        .collect();
    names.sort();
    names
}

/// RD-1650-04: a package that downloads to the folder of its category is around every package of
/// it, and counts only with a file inside.
#[tokio::test]
async fn a_package_around_the_folder_counts_once_it_has_a_file_in_it() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = open(temp.path()).await;
    let category = temp.path().join("Films");
    let folder = category.join("Release");
    std::fs::create_dir_all(folder.join("Extras")).expect("folders");
    let asking = package(&database, "asking", &folder).await;
    package(&database, "same", &folder).await;
    package(&database, "inside", &folder.join("Extras")).await;
    let around = package(&database, "around", &category).await;
    assert_eq!(
        with_files(&database, asking, &folder).await,
        ["inside", "same"]
    );

    let inside = folder.join("film.mkv").to_string_lossy().into_owned();
    database
        .record_package_outputs(around, vec![inside])
        .await
        .expect("record");
    assert_eq!(
        with_files(&database, asking, &folder).await,
        ["around", "inside", "same"]
    );
}

/// RD-1650-04: what an archive brought is a package's, file by file; the folder it created, whose
/// record ends in `/`, does not claim what else is in it.
#[tokio::test]
async fn the_files_of_a_neighbour_are_its_recorded_ones_and_not_its_folders() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = open(temp.path()).await;
    let folder = temp.path().join("Release");
    std::fs::create_dir(&folder).expect("folder");
    let asking = package(&database, "asking", &folder).await;
    let other = package(&database, "other", &folder).await;
    let file = folder.join("Extras").join("a.txt");
    database
        .record_package_outputs(
            other,
            vec![
                format!("{}/", folder.join("Extras").display()),
                file.to_string_lossy().into_owned(),
            ],
        )
        .await
        .expect("record");

    let neighbours = database
        .packages_with_files_in(asking, &folder)
        .await
        .expect("asked");
    assert_eq!(
        database
            .files_of_neighbours(&neighbours)
            .await
            .expect("files"),
        [file]
    );
}

/// RD-1650-04: a file an unpack only replaced is the package's too, though no reset deletes it.
#[tokio::test]
async fn the_files_of_a_neighbour_are_those_its_steps_name_as_well() {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = open(temp.path()).await;
    let folder = temp.path().join("Release");
    let other = package(&database, "other", &folder).await;
    let record = br#"{"files": ["CD1/a.txt"], "replaced": ["CD1/a.txt"], "renamed": []}"#;
    for (kind, record) in [
        (PostprocessKind::ExtractZip, record.to_vec()),
        (PostprocessKind::ExtractRar, b"no record".to_vec()),
    ] {
        database
            .checkpoint_postprocess_with(
                other.to_string(),
                kind,
                "own".to_owned(),
                PostprocessState::Completed,
                None,
                None,
                Some(record),
            )
            .await
            .expect("step");
    }
    assert_eq!(
        database
            .unpacked_files(other, &folder)
            .await
            .expect("files"),
        [folder.join("CD1").join("a.txt")]
    );
}
