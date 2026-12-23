//! Packages that share a folder keep their scratch files apart, by the rows as they stand when
//! a file's data goes (RD-1630-01 changed how those rows are read).

use rd_core::{DownloadId, DownloadState, PackageId};

use super::tests::paused_package;
use crate::SchedulerHandle;

/// A paused file of another package that downloads to `destination`.
async fn neighbour(scheduler: &SchedulerHandle, destination: &str, file_name: &str) -> DownloadId {
    let package_id = PackageId::new();
    scheduler
        .database
        .create_package(rd_db::NewPackage {
            id: package_id,
            name: format!("beside {file_name}"),
            destination: destination.to_owned(),
            category_id: None,
            priority: Some(rd_core::DownloadPriority::Normal),
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        })
        .await
        .expect("package");
    scheduler
        .database
        .create_download(rd_db::NewDownload {
            id: DownloadId::new(),
            package_id,
            source: "https://example.invalid/neighbour".parse().expect("url"),
            file_name: file_name.to_owned(),
            total_bytes: None,
            expected_checksum: None,
            account_id: None,
            proxy_profile_id: None,
            auth_profile: rd_core::AuthProfileSelection::Auto,
            initial_state: DownloadState::Paused,
            kind: rd_core::DownloadKind::Http,
            media: None,
            remote_credential_id: None,
            replay: None,
            mirror_group: None,
            enrichment: Vec::new(),
            secret_fragment: None,
        })
        .await
        .expect("download")
        .id
}

#[tokio::test]
async fn a_discard_spares_the_scratch_files_of_another_package_in_the_folder() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, destination) = paused_package(temporary.path()).await;
    std::fs::create_dir_all(&destination).expect("destination");
    let stored = scheduler
        .database
        .get_package(file.package_id)
        .await
        .expect("read")
        .expect("package")
        .destination;
    let own = destination.join("file.f137.bin.part");
    let longer = destination.join("file.extra.f137.bin.part");
    for path in [&own, &longer] {
        std::fs::write(path, b"x").expect("fragment");
    }
    neighbour(&scheduler, &stored, "file.extra.bin").await;

    scheduler.discard_partial(file.id).await.expect("discard");
    assert!(!own.exists(), "the file's own fragment goes");
    assert!(longer.exists(), "a longer name's fragment is that file's");

    // The same name in another package, at work: its fragments cannot be told from ours.
    let namesake = neighbour(&scheduler, &stored, "file.mkv").await;
    scheduler
        .database
        .transition_download(namesake, DownloadState::Downloading)
        .await
        .expect("downloading");
    std::fs::write(&own, b"x").expect("fragment");
    scheduler.discard_partial(file.id).await.expect("discard");
    assert!(own.exists(), "a running namesake's fragment stays");
}
