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

/// Another way to `folder`: a link to it below `directory`.
#[cfg(unix)]
fn link_to(folder: &std::path::Path, directory: &std::path::Path) -> String {
    let way = directory.join("way");
    std::os::unix::fs::symlink(folder, &way).expect("link");
    way.to_string_lossy().into_owned()
}

/// RD-1650-04: the other package names the folder through a link.
#[cfg(unix)]
#[tokio::test]
async fn a_discard_spares_the_scratch_files_of_a_package_that_names_the_folder_differently() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, file, destination) = paused_package(temporary.path()).await;
    std::fs::create_dir_all(&destination).expect("destination");
    let way = link_to(&destination, temporary.path());
    let own = destination.join("file.f137.bin.part");
    let longer = destination.join("file.extra.f137.bin.part");
    for path in [&own, &longer] {
        std::fs::write(path, b"x").expect("fragment");
    }
    neighbour(&scheduler, &way, "file.extra.bin").await;

    scheduler.discard_partial(file.id).await.expect("discard");

    assert!(!own.exists(), "the file's own fragment goes");
    assert!(longer.exists(), "a longer name's fragment is that file's");
}

/// RD-1650-04: the file "overwrite" is about to replace is asked for by where it lies.
#[cfg(unix)]
#[tokio::test]
async fn a_file_in_use_is_recognised_through_another_way_to_its_folder() {
    let temporary = tempfile::tempdir().expect("temporary directory");
    let (scheduler, _file, destination) = paused_package(temporary.path()).await;
    std::fs::create_dir_all(&destination).expect("destination");
    let way = link_to(&destination, temporary.path());
    let running = neighbour(&scheduler, &way, "film.mkv").await;
    scheduler
        .database
        .transition_download(running, DownloadState::Downloading)
        .await
        .expect("downloading");
    let taken = destination.join("film.mkv");
    std::fs::write(&taken, b"film").expect("file");
    std::fs::write(destination.join("film 2.mkv"), b"film").expect("file");

    assert!(scheduler.file_in_use(&taken, None).await.expect("asked"));
    assert!(
        !scheduler
            .file_in_use(&destination.join("film 2.mkv"), None)
            .await
            .expect("asked")
    );
}
