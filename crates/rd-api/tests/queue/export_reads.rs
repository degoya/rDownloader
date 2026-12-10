//! What exporting the download list reads (RD-1560-22): `all` reads the packages and the
//! downloads once, however many packages there are, and a request names at most 500 packages
//! and 500 downloads.

use crate::common;

use axum::http::StatusCode;
use common::{Harness, parked_harness, patch_json, post_json};
use serde_json::{Value, json};

/// `count` more packages of one paused link each.
async fn add_packages(harness: &Harness, count: usize) -> Vec<String> {
    let mut packages = Vec::with_capacity(count);
    for _ in 0..count {
        let url = format!("https://files.example/{}.bin", rd_core::PackageId::new());
        let (status, created) = post_json(
            &harness.router,
            "/api/v1/downloads",
            json!({ "url": url, "paused": true }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        packages.push(created["package_id"].as_str().expect("package").to_owned());
    }
    packages
}

/// `POST /api/v1/packages/export` of everything, and the statements it ran.
async fn export_all(harness: &Harness) -> (Value, common::Statements) {
    let ((status, file), reads) = common::statements_of(post_json(
        &harness.router,
        "/api/v1/packages/export",
        json!({ "all": true, "format": "rdlinks" }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{file}");
    (file, reads)
}

#[tokio::test]
async fn exporting_everything_reads_as_much_for_six_packages_as_for_two() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = parked_harness(directory.path()).await;
    let first = add_packages(&harness, 2).await;
    // A password comes along from the one read of the list, as from a package named by id.
    let (status, body) = patch_json(
        &harness.router,
        &format!("/api/v1/packages/{}", first[0]),
        json!({ "password": "archive secret" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (file, two) = export_all(&harness).await;
    assert_eq!(file["packages"].as_array().map(Vec::len), Some(2), "{file}");
    assert!(
        file["packages"]
            .as_array()
            .is_some_and(|packages| packages.iter().any(|p| p["password"] == "archive secret")),
        "{file}"
    );
    add_packages(&harness, 4).await;
    let (file, six) = export_all(&harness).await;
    assert_eq!(file["packages"].as_array().map(Vec::len), Some(6), "{file}");

    assert!(two.selects() > 0, "{two:?}");
    assert_eq!(two.selects(), six.selects(), "{two:?}\n{six:?}");
    assert_eq!(six.whole_table("packages"), 1, "{six:?}");
    assert_eq!(six.whole_table("downloads"), 1, "{six:?}");
}

#[tokio::test]
async fn more_than_500_package_or_download_ids_are_refused() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = parked_harness(directory.path()).await;
    // Ids of the right shape that no row has.
    let ids = |count: usize| -> Vec<String> {
        (0..count)
            .map(|_| rd_core::PackageId::new().to_string())
            .collect()
    };
    for field in ["package_ids", "download_ids"] {
        let (status, body) = post_json(
            &harness.router,
            "/api/v1/packages/export",
            json!({ field: ids(501), "format": "rdlinks" }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {body}");
        assert_eq!(body["code"], "request.bulk_range", "{field}: {body}");
        // 500 are taken: ids nobody has are the not-found of the first of them.
        let (status, body) = post_json(
            &harness.router,
            "/api/v1/packages/export",
            json!({ field: ids(500), "format": "rdlinks" }),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{field}: {body}");
    }
}
