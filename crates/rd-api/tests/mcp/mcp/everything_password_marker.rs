//! RD-1640-03 over MCP: a name that stays as it is stored is answered to a reading token without
//! the archive password in it, as the route behind the tool answers it.

use serde_json::json;

use super::{
    API_BEARER, CONFIG_BEARER, INTAKE_BEARER, QUEUE_BEARER, envelope, handshake, installation_parts,
};
use crate::common;

const PASSWORD: &str = "rd1640-over-mcp";

#[tokio::test]
async fn a_reading_token_is_told_a_name_without_its_password() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, database) = installation_parts(directory.path()).await;
    let package = rd_db::NewPackage {
        id: rd_core::PackageId::new(),
        name: "Release".to_owned(),
        destination: directory.path().to_string_lossy().into_owned(),
        category_id: None,
        priority: None,
        postprocess_level: None,
        script: None,
        enrichment: Vec::new(),
    };
    let package = database.create_package(package).await.expect("package");
    let name = format!("Disk{{{{{PASSWORD}}}}}.rar");
    let download = rd_db::NewDownload {
        id: rd_core::DownloadId::new(),
        package_id: package.id,
        source: format!("https://files.example.test/{name}")
            .parse()
            .expect("url"),
        file_name: name.clone(),
        total_bytes: None,
        expected_checksum: None,
        account_id: None,
        proxy_profile_id: None,
        auth_profile: rd_core::AuthProfileSelection::Auto,
        initial_state: rd_core::DownloadState::Paused,
        kind: rd_core::DownloadKind::Http,
        media: None,
        remote_credential_id: None,
        replay: None,
        mirror_group: None,
        enrichment: Vec::new(),
        secret_fragment: None,
    };
    let download = database.create_download(download).await.expect("download");

    for (tool, arguments) in [
        ("list_downloads", json!({})),
        ("get_download", json!({ "id": download.id })),
    ] {
        for (bearer, shown) in [
            (common::READ_BEARER, "Disk{{[redacted]}}.rar"),
            (QUEUE_BEARER, name.as_str()),
        ] {
            let session = handshake(&router, bearer).await;
            let answer = envelope(&router, bearer, &session, tool, &arguments).await;
            let answer = answer.to_string();
            assert!(answer.contains(shown), "{tool} {bearer}: {answer}");
            let told = answer.contains(PASSWORD);
            assert_eq!(told, bearer == QUEUE_BEARER, "{tool}: {answer}");
        }
    }

    // A search matches nothing in such a name for the reading token, and counts nothing.
    database
        .set_package_state(
            package.id,
            rd_core::PackageState::Completed,
            None,
            None,
            None,
        )
        .await
        .expect("finished");
    let part = &PASSWORD[..PASSWORD.len() / 2];
    for (tool, arguments) in [
        ("search_queue", json!({ "q": "Disk" })),
        ("list_downloads", json!({ "name_contains": part })),
        ("search_queue", json!({ "q": part })),
        ("list_download_history", json!({ "query": part })),
    ] {
        for bearer in [common::READ_BEARER, QUEUE_BEARER] {
            let session = handshake(&router, bearer).await;
            let answer = envelope(&router, bearer, &session, tool, &arguments).await;
            let answer = answer.to_string();
            let found = answer.contains("Disk");
            assert_eq!(found, bearer == QUEUE_BEARER, "{tool}: {answer}");
        }
    }
}

/// A tool outside `api:read` whose answer names what is stored follows its route as well.
#[tokio::test]
async fn a_subscription_s_items_are_told_as_the_route_tells_them() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, database) = installation_parts(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;
    let title = format!("Hit{{{{{PASSWORD}}}}}");
    let subscription =
        super::remaining::seed_indexer_hits(&router, &session, &database, &[title.as_str()]).await;
    let arguments = json!({ "id": subscription, "state": "all" });
    let whole = format!("Release.{title}");
    for (bearer, shown) in [
        (CONFIG_BEARER, "Release.Hit{{[redacted]}}"),
        (API_BEARER, whole.as_str()),
    ] {
        let session = handshake(&router, bearer).await;
        let tool = "list_subscription_items";
        let answer = envelope(&router, bearer, &session, tool, &arguments).await;
        let text = answer["result"]["content"][0]["text"].as_str();
        let page: serde_json::Value = serde_json::from_str(text.expect("text")).expect("json");
        let item = &page["items"][0];
        assert_eq!(item["title"], shown, "{bearer}: {page}");
        assert_eq!(item["has_password"], true, "{bearer}: {page}");
        assert!(item.get("password").is_none(), "{bearer}: {page}");
        let told = page.to_string().contains(PASSWORD);
        assert_eq!(told, bearer == API_BEARER, "{bearer}: {page}");
    }
}

#[tokio::test]
async fn an_imported_nzb_is_told_without_its_password() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    const NZB: &str = r#"<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">
  <file poster="tester" subject="release.bin">
    <groups><group>alt.binaries.test</group></groups>
    <segments><segment bytes="42" number="1">over-mcp@example.test</segment></segments>
  </file>
</nzb>"#;
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, _database) = installation_parts(directory.path()).await;
    let file_name = format!("Release{{{{{PASSWORD}}}}}.nzb");
    let arguments = json!({ "file_name": file_name, "content": STANDARD.encode(NZB) });
    for bearer in [INTAKE_BEARER, API_BEARER, INTAKE_BEARER] {
        let session = handshake(&router, bearer).await;
        let answer = envelope(&router, bearer, &session, "import_nzb", &arguments).await;
        let text = answer["result"]["content"][0]["text"].as_str();
        let row: serde_json::Value = serde_json::from_str(text.expect("text")).expect("json");
        assert_eq!(row["has_password"], true, "{bearer}: {row}");
        let told = row.to_string().contains(PASSWORD);
        assert_eq!(told, bearer == API_BEARER, "{bearer}: {row}");
    }
}
