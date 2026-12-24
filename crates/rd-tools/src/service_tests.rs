use crate::ToolError;

/// RA-TR-04: a manifest that cannot be fetched says why, not only reqwest's top line
/// "error sending request for url (…)".
#[tokio::test]
async fn an_unreachable_manifest_reports_the_cause() {
    // A port nothing listens on: bound and closed again, so the connect is refused.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("free port")
        .port();
    let error = super::fetch_manifest(
        &reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("client"),
        &format!("http://127.0.0.1:{port}/manifest.json"),
    )
    .await
    .expect_err("nothing answers");
    let ToolError::DownloadFailed { reason, .. } = error else {
        panic!("an unexpected error: {error}");
    };
    assert!(
        reason.to_lowercase().contains("connect"),
        "the cause was lost: {reason}"
    );
}

/// RD-1650-21: a stop between putting a version in place and activating it leaves a tool that is
/// installed and never used. Installing it again activates it, without a second download; a
/// version somebody chose stays the active one.
#[tokio::test]
async fn installing_again_activates_what_a_stop_left_inactive() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = rd_db::Database::open(directory.path().join("tools.sqlite3"))
        .await
        .expect("database");
    let root = crate::store_root(directory.path());
    for version in ["1.0", "2.0"] {
        let folder = root.join("yt-dlp").join(version);
        std::fs::create_dir_all(&folder).expect("version folder");
        std::fs::write(folder.join(super::executable_name("yt-dlp")), b"tool").expect("tool");
    }
    let service = super::ManagedToolService::new(
        database,
        root,
        rd_core::ManagedToolSettings {
            managed_tools_enabled: true,
            managed_tools_manifest_url: None,
            tool_compatibility_overrides: Vec::new(),
        },
    );
    service.load().await;
    let mut manifest = super::empty_manifest();
    for version in ["1.0", "2.0"] {
        manifest.tools.push(crate::ToolEntry {
            name: "yt-dlp".to_owned(),
            version: version.to_owned(),
            platform: crate::platform::current().to_owned(),
            // Nothing listens there: a second download would fail the install.
            url: "http://127.0.0.1:9/yt-dlp".to_owned(),
            sha256: "00".repeat(32),
            size: 4,
            archive: crate::ArchiveFormat::Raw,
            members: Vec::new(),
            min_app_version: None,
            max_app_version: None,
        });
    }
    service.adopt_unverified_manifest(manifest);
    let active = async || {
        service
            .status()
            .await
            .into_iter()
            .find(|tool| tool.name == "yt-dlp")
            .expect("yt-dlp")
            .active_version
    };
    assert_eq!(active().await, None);

    service.install("yt-dlp", Some("1.0")).await.expect("again");
    assert_eq!(active().await.as_deref(), Some("1.0"));

    service.install("yt-dlp", Some("2.0")).await.expect("other");
    assert_eq!(active().await.as_deref(), Some("1.0"));
}
