//! A package that is deleted is no news (RD-1640-07): its one event is neither a finished nor a
//! failed download to a notification, a webhook among them, nor a trigger to an automation.

use rd_core::{DownloadId, DownloadState, PackageId};

use super::{bursts::coalescing_kind, delivery_tests::fixture};

#[tokio::test]
async fn a_deleted_package_notifies_nobody_and_triggers_nothing() {
    let fixture = fixture().await;
    let database = &fixture.database;
    let package = PackageId::new();
    database
        .create_package(rd_db::NewPackage {
            id: package,
            name: "Release".to_owned(),
            destination: "/nowhere/Release".to_owned(),
            category_id: None,
            priority: None,
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        })
        .await
        .expect("package");
    // One failed, one finished, one never started: what the old way could report as a failure.
    let mut files = Vec::new();
    for (name, states) in [
        (
            "failed",
            &[DownloadState::Resolving, DownloadState::Failed][..],
        ),
        (
            "done",
            &[
                DownloadState::Resolving,
                DownloadState::Downloading,
                DownloadState::Verifying,
                DownloadState::Completed,
            ],
        ),
        ("paused", &[]),
    ] {
        let id = DownloadId::new();
        let file = rd_db::NewDownload {
            id,
            package_id: package,
            source: format!("https://files.example.test/{name}")
                .parse()
                .expect("url"),
            file_name: name.to_owned(),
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
        };
        database.create_download(file).await.expect("download");
        if !states.is_empty() {
            database
                .transition_download(id, DownloadState::Queued)
                .await
                .expect("queued");
        }
        for state in states {
            database
                .transition_download(id, *state)
                .await
                .expect("transition");
        }
        files.push(id);
    }

    let mut events = database.subscribe();
    let answers = database.delete_downloads(files).await.expect("batch");
    assert!(answers.iter().all(Result::is_ok), "{answers:?}");
    let told: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert_eq!(told.len(), 1, "{told:?}");
    let event = &told[0];
    assert_eq!(
        event.payload["removed_package_ids"],
        serde_json::json!([package])
    );
    assert_eq!(coalescing_kind(event), None);
    let notice = fixture.service.classify(event).await.expect("classified");
    assert!(notice.is_none(), "a notification for a deleted package");
    let trigger = crate::automation_context::classify(database, event).await;
    assert!(trigger.expect("classified").is_none(), "an automation ran");
}
