//! The bounds on what a guest hands back (RD-1560-10): one test per constant.

use rd_core::AccountId;
use rd_plugin_api::ClientIdentity;

use super::{
    MAX_FAILURE_MESSAGE_BYTES, MAX_FILE_NAME_BYTES, MAX_RESOLVED_HEADER_BYTES,
    MAX_RESOLVED_HEADERS, from_wit_checks, from_wit_download, from_wit_failure,
};
use crate::component::wit_types;

const DOMAIN: &str = "downloads.example.test";

fn identity() -> (ClientIdentity, wit_types::ClientIdentity) {
    let account = AccountId::new();
    (
        ClientIdentity {
            account_id: Some(account),
            proxy_profile_id: None,
            tls_revision: 3,
        },
        wit_types::ClientIdentity {
            account_id: Some(account.to_string()),
            proxy_profile_id: None,
            tls_revision: 3,
        },
    )
}

fn download(
    file_name: Option<String>,
    headers: Vec<wit_types::ResolvedHeader>,
) -> Result<rd_plugin_api::ResolvedDownload, rd_core::Failure> {
    let (expected, client) = identity();
    from_wit_download(
        wit_types::ResolvedDownload {
            url: format!("https://{DOMAIN}/file"),
            file_name,
            size: Some(2),
            headers,
            checksum_algorithm: None,
            checksum_value: None,
            client,
        },
        expected,
        &[DOMAIN.to_owned()],
    )
}

fn header(name: &str, value_bytes: usize) -> wit_types::ResolvedHeader {
    wit_types::ResolvedHeader {
        name: name.to_owned(),
        value: "v".repeat(value_bytes),
    }
}

/// A message of 1 MiB arrives with at most 2 KiB, cut on a character boundary; code and
/// category are untouched.
#[test]
fn a_one_mebibyte_failure_message_is_cut_to_two_kibibytes() {
    // Three bytes per character, so the cut cannot land on a boundary by luck.
    let message = "€".repeat(1024 * 1024 / 3);
    let failure = from_wit_failure(wit_types::Failure {
        category: wit_types::FailureKind::Permanent,
        message: message.clone(),
        code: Some("example.refused".to_owned()),
        params: Vec::new(),
    });

    assert!(failure.message.len() <= MAX_FAILURE_MESSAGE_BYTES);
    assert!(failure.message.len() > MAX_FAILURE_MESSAGE_BYTES - 3);
    assert!(message.starts_with(&failure.message));
    assert_eq!(failure.code.as_deref(), Some("example.refused"));

    let short = from_wit_failure(wit_types::Failure {
        category: wit_types::FailureKind::Permanent,
        message: "short".to_owned(),
        code: None,
        params: Vec::new(),
    });
    assert_eq!(short.message, "short");
}

#[test]
fn a_resolved_file_name_is_cut_to_its_bound() {
    let long = download(Some("n".repeat(64 * 1024)), Vec::new()).expect("resolved");
    assert_eq!(
        long.file_name.map(|name| name.len()),
        Some(MAX_FILE_NAME_BYTES)
    );
    let ordinary = download(Some("file.bin".to_owned()), Vec::new()).expect("resolved");
    assert_eq!(ordinary.file_name.as_deref(), Some("file.bin"));
}

#[test]
fn more_resolved_headers_than_the_bound_are_refused() {
    let fits: Vec<_> = (0..MAX_RESOLVED_HEADERS)
        .map(|index| header(&format!("x-{index}"), 8))
        .collect();
    assert_eq!(download(None, fits).expect("fits").headers.len(), 64);

    let over: Vec<_> = (0..=MAX_RESOLVED_HEADERS)
        .map(|index| header(&format!("x-{index}"), 8))
        .collect();
    let refused = download(None, over).expect_err("one header too many");
    assert_eq!(refused.code.as_deref(), Some("plugin.headers_too_large"));
}

#[test]
fn a_resolved_header_past_its_byte_bound_is_refused() {
    let at_bound = header("x-a", MAX_RESOLVED_HEADER_BYTES - 3);
    assert!(download(None, vec![at_bound]).is_ok());

    let refused = download(None, vec![header("x-a", MAX_RESOLVED_HEADER_BYTES)])
        .expect_err("one byte too many");
    assert_eq!(refused.code.as_deref(), Some("plugin.headers_too_large"));
}

fn check_result(url: &str, file_name: Option<String>) -> wit_types::LinkCheckResult {
    wit_types::LinkCheckResult {
        url: url.to_owned(),
        status: wit_types::LinkStatus::Online,
        file_name,
        size: None,
    }
}

/// At most one result per requested link, each for a link that was asked about.
#[test]
fn check_results_are_bounded_by_the_request() {
    let requested = vec![format!("https://{DOMAIN}/a"), format!("https://{DOMAIN}/b")];
    let answered = from_wit_checks(
        vec![
            check_result(&requested[1], None),
            check_result(&requested[0], Some("n".repeat(64 * 1024))),
        ],
        &requested,
    )
    .expect("answered");
    assert_eq!(answered.len(), 2);
    assert_eq!(
        answered[1].file_name.as_ref().map(String::len),
        Some(MAX_FILE_NAME_BYTES)
    );

    let too_many = from_wit_checks(
        vec![
            check_result(&requested[0], None),
            check_result(&requested[1], None),
            check_result(&requested[0], None),
        ],
        &requested,
    )
    .expect_err("three results for two links");
    assert_eq!(
        too_many.code.as_deref(),
        Some("plugin.check_results_too_many")
    );

    let stranger = from_wit_checks(
        vec![check_result(&format!("https://{DOMAIN}/c"), None)],
        &requested,
    )
    .expect_err("a link nobody asked about");
    assert_eq!(stranger.code.as_deref(), Some("plugin.unexpected_url"));
}
