//! The name a media download writes to belongs to one row of a folder (RD-1620-12).

use rd_core::{DownloadId, DownloadKind, DownloadState, MediaKind, PackageId};

use crate::{Database, NewDownload, NewPackage};

/// A queued video called `clip.mp4` in a package of its own that stores into `folder`.
async fn video(database: &Database, folder: &str) -> DownloadId {
    let package_id = PackageId::new();
    database
        .create_package(NewPackage {
            id: package_id,
            name: "clip".to_owned(),
            destination: folder.to_owned(),
            category_id: None,
            priority: Some(rd_core::DownloadPriority::Normal),
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        })
        .await
        .expect("package");
    let selection = rd_core::MediaSelection {
        page_url: "https://video.example/watch".parse().expect("url"),
        variant_id: "best".to_owned(),
        format: "b".to_owned(),
        kind: MediaKind::Video,
        ext: "mp4".to_owned(),
        title: "clip".to_owned(),
        contract_version: rd_core::MEDIA_CONTRACT_VERSION,
        criteria: None,
        resolved: None,
    };
    database
        .create_download(NewDownload {
            id: DownloadId::new(),
            package_id,
            source: selection.page_url.clone(),
            file_name: "clip.mp4".to_owned(),
            total_bytes: None,
            expected_checksum: None,
            account_id: None,
            proxy_profile_id: None,
            auth_profile: rd_core::AuthProfileSelection::Auto,
            initial_state: DownloadState::Queued,
            kind: DownloadKind::Media,
            media: Some(selection),
            replay: None,
            remote_credential_id: None,
            mirror_group: None,
            enrichment: Vec::new(),
            secret_fragment: None,
        })
        .await
        .expect("download")
        .id
}

async fn claim(database: &Database, id: DownloadId, name: &str) -> bool {
    database
        .claim_media_output(id, name.to_owned(), format!("{name}.mp4"))
        .await
        .expect("claim")
}

async fn complete(database: &Database, id: DownloadId) {
    for state in [
        DownloadState::Resolving,
        DownloadState::Downloading,
        DownloadState::Verifying,
    ] {
        database
            .transition_download(id, state)
            .await
            .expect("transition");
    }
    database
        .complete_download(id, "clip.mp4".to_owned(), None)
        .await
        .expect("complete");
}

#[tokio::test]
async fn one_unfinished_download_holds_a_name_in_its_folder() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = crate::tests::temp_database(directory.path()).await;
    let first = video(&database, "/downloads/clip").await;
    let second = video(&database, "/downloads/clip").await;
    let elsewhere = video(&database, "/downloads/other").await;

    assert_eq!(
        database.claimed_media_output(first).await.expect("read"),
        None
    );
    assert!(claim(&database, first, "clip").await);
    assert!(claim(&database, first, "clip").await, "and keeps it");
    assert!(!claim(&database, second, "Clip").await);
    assert!(claim(&database, elsewhere, "clip").await);
    assert!(claim(&database, second, "clip (1)").await);

    let row = database
        .get_download(second)
        .await
        .expect("get")
        .expect("exists");
    assert_eq!(row.file_name, "clip (1).mp4");
    // The selection beside the claim reads as before.
    assert_eq!(row.media.expect("selection").title, "clip");
    assert_eq!(
        database.claimed_media_output(second).await.expect("read"),
        Some("clip (1)".to_owned())
    );
}

/// What lies on disk speaks for a finished download; its name may be taken once that is gone.
#[tokio::test]
async fn a_finished_download_gives_its_name_to_the_next_and_a_reset_one_keeps_it() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = crate::tests::temp_database(directory.path()).await;
    let first = video(&database, "/downloads/clip").await;
    let second = video(&database, "/downloads/clip").await;
    assert!(claim(&database, first, "clip").await);
    complete(&database, first).await;
    database.reset_download(first).await.expect("reset");
    assert_eq!(
        database.claimed_media_output(first).await.expect("read"),
        Some("clip".to_owned())
    );
    assert!(!claim(&database, second, "clip").await);

    complete(&database, first).await;
    assert!(claim(&database, second, "clip").await);
    assert_eq!(
        database.claimed_media_output(first).await.expect("read"),
        None
    );
}
