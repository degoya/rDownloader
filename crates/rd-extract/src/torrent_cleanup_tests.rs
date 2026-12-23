//! RD-1640-11: a torrent is shared with all its files, so the cleanup takes none of them.

use rd_core::{DownloadKind, PackageId};
use rd_db::NewPackage;

use crate::{
    tests::{run_extraction, seed_completed_file},
    unwrap_job_tests::database_with,
};

/// What the default settings remove from any other package, and the one file that always stays.
const FILES: [&str; 4] = [
    "film.mkv",
    "film.nfo",
    "Sample/film-sample.mkv",
    "sub/film.sfv",
];

/// The files of [`FILES`] left after a package of `kind` was processed with the settings the
/// program comes with.
async fn left_after(kind: DownloadKind) -> Vec<&'static str> {
    let temp = tempfile::tempdir().expect("tempdir");
    let database = database_with(temp.path(), serde_json::json!({})).await;
    let folder = temp.path().join("library").join("Film");
    let package = database
        .create_package_of_kind(
            NewPackage {
                id: PackageId::new(),
                name: "Film".to_owned(),
                destination: folder.to_string_lossy().into_owned(),
                category_id: None,
                priority: None,
                postprocess_level: None,
                script: None,
                enrichment: Vec::new(),
            },
            kind,
        )
        .await
        .expect("package");
    for name in FILES {
        let path = folder.join(name);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(path, b"data").expect("file");
        seed_completed_file(&database, package.id, name).await;
    }

    run_extraction(&database, temp.path(), package.id).await;

    FILES
        .into_iter()
        .filter(|name| folder.join(name).is_file())
        .collect()
}

#[tokio::test]
async fn the_cleanup_takes_nothing_from_a_torrent() {
    assert_eq!(left_after(DownloadKind::Torrent).await, FILES);
}

#[tokio::test]
async fn the_cleanup_still_tidies_every_other_package() {
    for kind in [DownloadKind::Http, DownloadKind::Usenet] {
        assert_eq!(left_after(kind).await, ["film.mkv"], "{kind:?}");
    }
}
