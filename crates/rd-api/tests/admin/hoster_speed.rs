//! The speed per hoster over REST (RD-1750-02); the tool is called in `mcp/mcp/id_free_reads.rs`.

use crate::common;

use axum::http::StatusCode;
use common::{READ_BEARER, auth_harness, get_json, get_with_bearer, post_json, test_harness};
use rd_db::{EVERY_HOSTER, HosterSpeedFigures, OTHER_ADDRESSES};
use serde_json::json;

fn figures(hoster: &str, via: &str, seconds: u64, rate: u64) -> HosterSpeedFigures {
    HosterSpeedFigures {
        hoster: hoster.to_owned(),
        via: via.to_owned(),
        bytes: seconds * rate,
        active_ms: seconds * 1_000,
        peak_bytes_per_second: rate,
        line_bytes: seconds * rate,
        limited_ms: 0,
        braked_ms: 0,
    }
}

fn measured() -> Vec<HosterSpeedFigures> {
    vec![
        figures(EVERY_HOSTER, "", 300, 1_000),
        figures("fast.example", "", 100, 1_000),
        figures("slow.example", "service", 100, 100),
        figures(OTHER_ADDRESSES, "", 10, 100),
    ]
}

/// A status page reads the figures: known hosters by name, everything else without one.
#[tokio::test]
async fn the_speed_per_hoster_is_a_status_pages_to_read() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = auth_harness(directory.path()).await;
    harness
        .database
        .record_hoster_speed(measured())
        .await
        .expect("figures");

    let (status, body) = get_with_bearer(
        &harness.router,
        "/api/v1/stats/hosters?range=week",
        READ_BEARER,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["range"], "week");
    assert_eq!(body["overall"]["peak_bytes_per_second"], 1_000);
    let hosters = body["hosters"].as_array().expect("hosters");
    assert_eq!(hosters.len(), 3, "{body}");
    assert_eq!(hosters[0]["hoster"], "fast.example");
    assert_eq!(hosters[0]["verdict"], "line_full");
    assert_eq!(hosters[1]["via"], "service");
    assert_eq!(hosters[1]["average_bytes_per_second"], 100);
    assert_eq!(hosters[1]["verdict"], "hoster_slower");
    assert!(hosters[2]["hoster"].is_null(), "{body}");
    assert_eq!(hosters[2]["verdict"], "too_little");

    let (status, _) = get_with_bearer(
        &harness.router,
        "/api/v1/stats/hosters?range=decade",
        READ_BEARER,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// Clearing the statistics takes the speeds with them.
#[tokio::test]
async fn clearing_the_statistics_clears_the_speeds() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    harness
        .database
        .record_hoster_speed(measured())
        .await
        .expect("figures");
    let (status, body) = post_json(
        &harness.router,
        "/api/v1/stats/transfers/clear",
        json!({ "confirmed": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, body) = get_json(&harness.router, "/api/v1/stats/hosters").await;
    assert_eq!(body["hosters"], json!([]));
}
