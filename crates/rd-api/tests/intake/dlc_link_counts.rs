//! A DLC of any size up to the link-file bound arrives whole (RD-1610-04).
//!
//! The import used to borrow the capture batch's bound of 100 links, so every container with
//! more files was refused as a whole. These tests build a synthetic container in the test, with
//! made-up links under `example.invalid`, and point the import at a stand-in for the decryption
//! service on the loopback interface: nothing reaches a real service.

use crate::common;

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use aes::Aes128;
use axum::{Router, http::StatusCode, routing::get};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use cbc::cipher::{
    BlockModeEncrypt, KeyIvInit,
    block_padding::{NoPadding, Pkcs7},
};
use common::{Upload, get_json, put_json, test_router};

/// The DLC import route, with a `.dlc` file.
const DLC: Upload<'static> = Upload {
    uri: "/api/v1/dlc/import",
    file_name: "release.dlc",
    part_type: "application/x-dlc",
};

/// The key the synthetic container is encrypted with.
const CONTAINER_KEY: &[u8; 16] = b"0123456789abcdef";
/// The key pair the service's answer is encrypted for (`rd_collector::DLCRYPT_DEST_TYPE`).
const RC_KEY: &[u8; 16] = b"cb99b5cbc24db398";
const RC_IV: &[u8; 16] = b"9bc24cb995cb8db3";

/// A container with `links` made-up files in one package, and the service's answer for it.
fn synthetic_dlc(links: usize) -> (Vec<u8>, String) {
    let files: String = (0..links)
        .map(|index| {
            let url = format!("https://files.example.invalid/release/part{index:04}.rar");
            let name = format!("part{index:04}.rar");
            format!(
                "<file><url>{}</url><filename>{}</filename><size>{}</size></file>",
                BASE64.encode(url),
                BASE64.encode(name),
                BASE64.encode("1048576"),
            )
        })
        .collect();
    let xml = format!(
        "<dlc><header><generator><app>test</app></generator></header><content>\
         <package name=\"{}\">{files}</package></content></dlc>",
        BASE64.encode("Synthetic Release"),
    );
    let plaintext = BASE64.encode(xml);
    let mut buffer = vec![0_u8; plaintext.len() + 16];
    buffer[..plaintext.len()].copy_from_slice(plaintext.as_bytes());
    let payload = cbc::Encryptor::<Aes128>::new(CONTAINER_KEY.into(), CONTAINER_KEY.into())
        .encrypt_padded::<Pkcs7>(&mut buffer, plaintext.len())
        .expect("encrypt the container")
        .to_vec();
    let mut wrapped = *CONTAINER_KEY;
    cbc::Encryptor::<Aes128>::new(RC_KEY.into(), RC_IV.into())
        .encrypt_padded::<NoPadding>(&mut wrapped, 16)
        .expect("wrap the key");
    let container = format!("{}{}", BASE64.encode(&payload), BASE64.encode([7_u8; 64]));
    (
        container.into_bytes(),
        format!("<rc>{}</rc>", BASE64.encode(wrapped)),
    )
}

/// The stand-in for the decryption service: it answers every call with `answer` and counts them.
async fn service(answer: String) -> (rd_testkit::TestServer, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let router = Router::new().route(
        "/dlcrypt/service.php",
        get(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            let answer = answer.clone();
            async move { answer }
        }),
    );
    (rd_testkit::serve(router).await, calls)
}

/// Turns the DLC import on and points it at `endpoint`.
async fn enable_dlc(router: &Router, endpoint: &str) {
    let (status, mut settings) = get_json(router, "/api/v1/settings").await;
    assert_eq!(status, StatusCode::OK, "settings: {settings}");
    settings["admin_login_disabled"] = serde_json::Value::Bool(true);
    settings["dlc_service_enabled"] = serde_json::Value::Bool(true);
    settings["dlc_service_endpoint"] = serde_json::Value::String(endpoint.to_owned());
    let (status, body) = put_json(router, "/api/v1/settings", settings).await;
    assert_eq!(status, StatusCode::OK, "settings saved: {body}");
}

/// Imports a synthetic container of `links` files; the status, the body and the service calls.
async fn import(links: usize) -> (StatusCode, serde_json::Value, usize) {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let (container, answer) = synthetic_dlc(links);
    let (server, calls) = service(answer).await;
    enable_dlc(&router, &server.url("/dlcrypt/service.php")).await;
    let (status, body) = common::import(&router, DLC, &container).await;
    // `directory` holds the database and lives until here, past every request above.
    (status, body, calls.load(Ordering::SeqCst))
}

#[tokio::test]
async fn every_file_of_a_container_reaches_the_linkgrabber() {
    for links in [50, 100, 101, 150, 500] {
        let (status, body, calls) = import(links).await;
        assert_eq!(status, StatusCode::CREATED, "{links} links: {body}");
        assert_eq!(calls, 1, "{links} links: one call to the service");
        assert_eq!(
            body["candidates"].as_array().map(Vec::len),
            Some(links),
            "{links} links: every file is a candidate"
        );
    }
}

#[tokio::test]
async fn a_container_takes_as_many_links_as_a_link_file() {
    let (status, body, _) = import(2_000).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["candidates"].as_array().map(Vec::len), Some(2_000));

    let (status, body, calls) = import(2_001).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "rdlinks.links_limit", "{body}");
    assert_eq!(body["params"]["max"], "2000", "{body}");
    assert_eq!(calls, 1, "the bound is checked after decryption");
}
