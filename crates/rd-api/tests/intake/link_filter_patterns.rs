//! A LinkFilter's name pattern is checked when it is saved with the function the LinkGrabber
//! compiles it with (`rd_collector::compile_name_pattern`, RD-1500-03): what is accepted here
//! compiles there, within the same 1 MiB ceiling.

use crate::common;

use axum::http::StatusCode;
use common::{get_json, post_json, test_router};
use serde_json::json;

/// `\w{100}` is a hundred copies of the Unicode word class, some 5 MB compiled: within the
/// `regex` crate's 10 MiB default, past 1 MiB. Refused as a regex with the code of an invalid
/// pattern; `(?i)\.nfo$` is kept.
#[tokio::test]
async fn a_name_pattern_past_one_mebibyte_is_refused() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;

    let (status, body) = post_json(
        &router,
        "/api/v1/link-filters",
        json!({
            "name": "large",
            "action": "hide",
            "name_pattern": r"\w{100}",
            "name_syntax": "regex",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "link_filter.name_pattern_invalid", "{body}");

    let (status, body) = post_json(
        &router,
        "/api/v1/link-filters",
        json!({
            "name": "nfo",
            "action": "hide",
            "name_pattern": r"(?i)\.nfo$",
            "name_syntax": "regex",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["name_pattern"], r"(?i)\.nfo$", "{body}");
    let (_, stored) = get_json(&router, "/api/v1/link-filters").await;
    assert_eq!(stored.as_array().map(Vec::len), Some(1), "{stored}");
}
