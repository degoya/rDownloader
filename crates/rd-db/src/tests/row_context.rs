//! What a row's own actions need of the rows around it, each in one query (RD-1630-01).

use rd_core::{DownloadId, DownloadPriority, DownloadState, PackageId, SeedingPolicyOverride};

use super::{dispatch_reads::category, download_batches::package};
use crate::{Database, FolderFile, NewPackage};

#[tokio::test]
async fn the_files_of_a_folder_are_every_package_s_but_the_row_itself() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = crate::tests::temp_database(directory.path()).await;
    // The same name is the same folder in this fixture.
    let (_, own) = shared(&database, directory.path(), 2).await;
    let (_, beside) = shared(&database, directory.path(), 1).await;
    let normal = DownloadPriority::Normal;
    package(&database, directory.path(), "elsewhere", normal, 3).await;
    database
        .transition_download(beside[0], DownloadState::Resolving)
        .await
        .expect("resolving");

    let folder = directory.path().join("shared");
    let mut files = database
        .folder_files(&folder.to_string_lossy(), own[0])
        .await
        .expect("files");
    files.sort_by(|one, other| one.file_name.cmp(&other.file_name));
    let file = |file_name: &str, state| FolderFile {
        file_name: file_name.to_owned(),
        state,
    };
    assert_eq!(
        files,
        [
            file("0.bin", DownloadState::Resolving),
            file("1.bin", DownloadState::Queued),
        ]
    );
}

async fn shared(
    database: &Database,
    directory: &std::path::Path,
    files: usize,
) -> (PackageId, Vec<DownloadId>) {
    package(
        database,
        directory,
        "shared",
        DownloadPriority::Normal,
        files,
    )
    .await
}

#[tokio::test]
async fn a_row_s_category_answers_with_its_seeding_override() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = crate::tests::temp_database(directory.path()).await;
    let (_, without) = shared(&database, directory.path(), 1).await;
    let category = category(&database, directory.path()).await;
    let package_id = PackageId::new();
    database
        .create_package(NewPackage {
            id: package_id,
            name: "seeds".to_owned(),
            destination: directory.path().to_string_lossy().into_owned(),
            category_id: Some(category),
            priority: Some(DownloadPriority::Normal),
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        })
        .await
        .expect("package");
    let seed = super::torrent_state::torrent_row_of(&database, package_id).await;
    let read = async |id| database.category_seeding_of(id).await.expect("read");

    assert_eq!(read(seed).await, None, "the category overrides nothing");
    let mut policy = SeedingPolicyOverride::default();
    policy.set_ratio(Some(2.5));
    database
        .set_category_seeding_policy(category, Some(policy))
        .await
        .expect("policy");
    assert_eq!(read(seed).await, Some(policy));
    assert_eq!(read(without[0]).await, None, "no category");
    assert_eq!(read(DownloadId::new()).await, None, "no row");
}
