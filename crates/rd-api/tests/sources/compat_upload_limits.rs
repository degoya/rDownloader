//! The compatibility adapters' upload routes take more than the 2 MiB default (RD-1560-09):
//! SABnzbd's `addfile` and qBittorrent's `torrents/add`, each with a form of three MiB.
//!
//! Neither adapter answers a body over its limit with a `413`: SABnzbd says `status: false`, and
//! qBittorrent answers `415`. So each case is one that succeeds -- an NZB queued, a magnet added
//! -- after a three-MiB part the form has to be read past.

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};

use crate::common::{self, API_BEARER, auth_harness};
use crate::compat_arr::minimal_nzb;

const BOUNDARY: &str = "----uploadlimit";
const PADDING: usize = 3 * 1024 * 1024;
const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

/// A form whose first part is three MiB of an ignored field, then `parts`.
fn padded_form(parts: &str) -> Vec<u8> {
    let mut body =
        format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"padding\"\r\n\r\n")
            .into_bytes();
    body.resize(body.len() + PADDING, b'x');
    body.extend_from_slice(format!("\r\n{parts}--{BOUNDARY}--\r\n").as_bytes());
    body
}

fn post(uri: &str, body: Vec<u8>, cookie: bool) -> Request<Body> {
    let mut builder = common::request_to("POST", uri).header(
        header::CONTENT_TYPE,
        format!("multipart/form-data; boundary={BOUNDARY}"),
    );
    if cookie {
        builder = builder.header(header::COOKIE, format!("SID={API_BEARER}"));
    }
    builder.body(Body::from(body)).expect("request")
}

#[tokio::test]
async fn sab_addfile_reads_a_form_past_the_default_limit() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = auth_harness(directory.path()).await;
    let nzb = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"nzbfile\"; filename=\"Large.Form.nzb\"\r\nContent-Type: application/x-nzb\r\n\r\n{}\r\n",
        minimal_nzb("Large.Form")
    );
    let uri = format!("/api?mode=addfile&apikey={API_BEARER}&output=json");
    let (status, _, body) =
        common::send_text(&harness.router, post(&uri, padded_form(&nzb), false)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let answer: serde_json::Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(answer["status"], true, "{answer}");
}

#[tokio::test]
async fn qbittorrent_add_reads_a_form_past_the_default_limit() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::harness(
        directory.path(),
        common::Options::default().login().parked(),
    )
    .await;
    let magnet = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"urls\"\r\n\r\nmagnet:?xt=urn:btih:{HASH}&dn=Large.Form\r\n"
    );
    let (status, _, body) = common::send_text(
        &harness.router,
        post("/api/v2/torrents/add", padded_form(&magnet), true),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let downloads = harness.database.list_downloads().await.expect("downloads");
    assert_eq!(downloads.len(), 1, "{downloads:?}");
}
