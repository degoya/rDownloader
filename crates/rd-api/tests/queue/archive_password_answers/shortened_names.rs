//! Names that are only a piece of a download address (RD-1650-28): a caller without `api:queue`
//! is told the host instead, and a search by name finds what that caller is told.

use serde_json::{Value, json};

use super::{
    CONFIG_BEARER, INTAKE_BEARER, SECRETS_BEARER, harness,
    shortened_addresses::{PART, read},
};
use crate::{
    archive_password_scope::QUEUE_BEARER,
    common::{self, API_BEARER, Harness, READ_BEARER, get_with_bearer},
    download_list::paused_row,
};

const HOST: &str = "hoster.example.test";

/// A finished package called after the last part of its file's address, as a link nobody has
/// resolved yet names it.
async fn named_after_the_address(directory: &std::path::Path) -> (Harness, String, String) {
    let harness = harness(directory).await;
    let database = &harness.database;
    let package = rd_core::PackageId::new();
    database
        .create_package(rd_db::NewPackage {
            id: package,
            name: PART.to_owned(),
            destination: directory.join(PART).to_string_lossy().into_owned(),
            category_id: None,
            priority: None,
            postprocess_level: None,
            script: None,
            enrichment: Vec::new(),
        })
        .await
        .expect("package");
    let mut row = paused_row(package, 1);
    row.source = format!("https://{HOST}/file/{PART}.html")
        .parse()
        .expect("url");
    row.file_name = PART.to_uppercase();
    let download = database.create_download(row).await.expect("download").id;
    let completed = rd_core::PackageState::Completed;
    database
        .set_package_state(package, completed, None, None, None)
        .await
        .expect("finished");
    (harness, package.to_string(), download.to_string())
}

#[tokio::test]
async fn a_name_that_is_a_piece_of_the_address_is_told_as_the_host() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (harness, package, download) = named_after_the_address(directory.path()).await;
    for uri in [
        "/api/v1/downloads".to_owned(),
        format!("/api/v1/downloads/{download}"),
        "/api/v1/packages".to_owned(),
        format!("/api/v1/packages/{package}"),
        "/api/v1/history".to_owned(),
        "/api/v1/history/export".to_owned(),
        "/api/v1/history/export?format=ndjson".to_owned(),
    ] {
        for bearer in [READ_BEARER, INTAKE_BEARER, CONFIG_BEARER] {
            let (body, _) = read(&harness, &uri, bearer).await;
            let folded = body.to_lowercase();
            assert!(!folded.contains(PART), "{bearer} {uri}: {body}");
            assert!(body.contains(HOST), "{bearer} {uri}: {body}");
        }
        for bearer in [QUEUE_BEARER, API_BEARER] {
            let (body, _) = read(&harness, &uri, bearer).await;
            assert!(body.contains(PART), "{bearer} {uri}: {body}");
        }
    }
    let session = common::sign_in(&harness.router, "a-sign-in-password").await;
    let uri = format!("/api/v1/packages/{package}");
    let (_, whole) = common::get_with_cookie(&harness.router, &uri, &session).await;
    assert_eq!(whole["name"], PART, "{whole}");
}

#[tokio::test]
async fn a_search_by_name_finds_what_the_caller_is_told() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (harness, _, _) = named_after_the_address(directory.path()).await;
    for uri in ["/api/v1/queue/search?q=", "/api/v1/history?q="] {
        for (bearer, finds) in [(READ_BEARER, false), (QUEUE_BEARER, true)] {
            for term in [PART, &PART[..6]] {
                let (body, _) = read(&harness, &format!("{uri}{term}"), bearer).await;
                let found = body.contains(PART) || body.contains(HOST);
                assert_eq!(found, finds, "{bearer} {uri}{term}: {body}");
            }
        }
    }
}

/// The info hash finds the swarm as the magnet link does; the key of a remote job is one, too.
#[tokio::test]
async fn an_info_hash_goes_with_the_magnet_link() {
    let directory = tempfile::tempdir().expect("tempdir");
    let stored = super::shortened_addresses::stored(directory.path()).await;
    let hash = "ab".repeat(20);
    let router = &stored.harness.router;
    let uri = format!("/api/v1/downloads/{}/torrent", stored.torrent);
    for (bearer, told) in [
        (READ_BEARER, Value::Null),
        (QUEUE_BEARER, json!(hash.clone())),
    ] {
        let (_, answer) = get_with_bearer(router, &uri, bearer).await;
        assert_eq!(answer["info_hash"], told, "{bearer}: {answer}");
    }

    let database = &stored.harness.database;
    let account = database
        .create_account(rd_db::NewAccount {
            provider: "torbox".to_owned(),
            label: "TorBox".to_owned(),
            username: None,
            credential_mode: None,
            secret_ref: None,
            cookie_ref: None,
            proxy_profile_id: None,
            enabled: true,
        })
        .await
        .expect("account");
    database
        .claim_remote_job(rd_db::ClaimRemoteJob {
            id: rd_core::RemoteJobId::new(),
            account_id: account.id,
            plugin_id: "019d0000-0000-7000-8000-00000000011e".to_owned(),
            content_key: format!("torrent:{hash}"),
            source_kind: rd_core::RemoteJobSourceKind::Address,
            source: format!("https://{HOST}/get/{PART}").into_bytes(),
            source_name: Some(PART.to_owned()),
            package_id: None,
        })
        .await
        .expect("claim");
    let uri = "/api/v1/remote-jobs";
    let (_, told) = get_with_bearer(router, uri, SECRETS_BEARER).await;
    assert_eq!(told[0]["content_key"], "", "{told}");
    assert_eq!(told[0]["source_name"], HOST, "{told}");
    let (_, whole) = get_with_bearer(router, uri, API_BEARER).await;
    assert_eq!(whole[0]["content_key"], format!("torrent:{hash}"));
    assert_eq!(whole[0]["source_name"], PART);
}
