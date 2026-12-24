//! A destination is told the host when a name is only a piece of the address (RD-1650-28).

use rd_core::{DownloadId, DownloadState, EventEnvelope, EventKind, PackageId, PackageState};

use super::delivery_tests::fixture;

#[tokio::test]
async fn a_notification_names_the_host_when_the_name_is_a_piece_of_the_address() {
    let fixture = fixture().await;
    let database = &fixture.database;
    let package = PackageId::new();
    database
        .create_package(rd_db::NewPackage {
            id: package,
            name: "Rd1650Part".to_owned(),
            destination: "/nowhere/Rd1650Part".to_owned(),
            category_id: None,
            priority: None,
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        })
        .await
        .expect("package");
    let id = DownloadId::new();
    database
        .create_download(rd_db::NewDownload {
            id,
            package_id: package,
            source: "https://hoster.example.test/x/rd1650part"
                .parse()
                .expect("url"),
            file_name: "rd1650part".to_owned(),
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
        .expect("download");
    database
        .set_package_state(package, PackageState::Completed, None, None, None)
        .await
        .expect("finished");

    let service = &fixture.service;
    let told = service.package_told(package).await.expect("read");
    let told = told.expect("the package");
    assert_eq!(told.name, "hoster.example.test");
    assert_eq!(told.destination, "/nowhere/hoster.example.test");
    let file = service
        .file_told(id)
        .await
        .expect("read")
        .expect("the file");
    assert_eq!(file.file_name, "hoster.example.test");

    let event = EventEnvelope::new(
        EventKind::PackageState,
        serde_json::json!({ "package_id": package, "state": "completed" }),
    );
    let notice = service.classify(&event).await.expect("classified");
    assert!(notice.is_some(), "a finished package is news");
}
