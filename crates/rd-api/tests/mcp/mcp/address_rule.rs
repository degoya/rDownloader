//! RD-1190-18: an address an agent hands to `add_downloads` keeps to the address rule a
//! stranger's link keeps to (RD-150-03). A literal address in the local network is refused with
//! `mirror.internal_address`; a name is written with its address as its one source row, held to
//! the public internet, so the transfer refuses it too should it resolve inward. The links of a
//! container handed to `import_container` keep to the same rule in every format (RD-1650-09).

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};

use super::{API_BEARER, common, everything::installation_parts, everything::ok, handshake};

#[tokio::test]
async fn an_agent_cannot_queue_an_address_in_the_local_network() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, database) = installation_parts(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;
    let added = ok(
        &router,
        &session,
        "add_downloads",
        serde_json::json!({
            "urls": ["http://192.168.1.10/release.bin", "https://files.example.invalid/release.bin"],
            "start_paused": true
        }),
    )
    .await;
    let failed = added["failed"].as_array().expect("failed");
    assert_eq!(failed.len(), 1, "{added}");
    assert_eq!(
        failed[0]["url"], "http://192.168.1.10/release.bin",
        "{added}"
    );
    assert_eq!(failed[0]["code"], rd_core::CODE_INTERNAL_ADDRESS, "{added}");
    let created = added["created"].as_array().expect("created");
    assert_eq!(created.len(), 1, "{added}");
    let id: rd_core::DownloadId = created[0]["download"]["id"]
        .as_str()
        .expect("download id")
        .parse()
        .expect("an id");
    let rows = database.download_sources(id).await.expect("sources");
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(!rows[0].local_network, "{rows:?}");
}

#[tokio::test]
async fn links_of_a_container_an_agent_imports_keep_to_the_public_internet() {
    const FORMATS: [&str; 6] = ["rdlinks", "dlc", "ccf", "rsdf", "crawljob", "txt"];
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::test_harness(directory.path()).await;
    let (server, _) = common::decryption_service().await;
    common::use_decryption_service(&harness.router, &server).await;
    // The settings are written; from here on a caller is who its bearer says.
    harness.state.access.auth.set_disabled(false);
    let session = handshake(&harness.router, API_BEARER).await;

    for format in FORMATS {
        ok(
            &harness.router,
            &session,
            "import_container",
            serde_json::json!({
                "content": BASE64.encode(common::container_with_inner_addresses(format)),
                "file_name": format!("release.{format}"),
            }),
        )
        .await;
    }
    common::assert_links_follow_the_rule(&harness, &FORMATS, false).await;
}
