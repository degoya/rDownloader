//! RD-1750-01: the theme and the accent every browser takes. Kept in the settings document,
//! refused when the interface has none of that name, written into the start page -- which is
//! served before anybody signed in -- and carried by the settings backup. A backup written
//! before there was a choice gives the defaults.

use axum::{
    Router,
    body::Body,
    http::{StatusCode, header},
};
use serde_json::{Value, json};

use crate::common::{self, get_json, patch_json, post_json_strict, test_harness, test_router};

const SETTINGS: &str = "/api/v1/settings";

/// Saves the two names. The harness switches the sign-in off in memory only; the route saves the
/// stored document, whose default is on, so each save switches it off again.
async fn save(router: &Router, mut patch: Value) -> (StatusCode, Value) {
    patch["admin_login_disabled"] = json!(true);
    patch_json(router, SETTINGS, patch).await
}

/// The opening tag of the start page, asked for without a token.
async fn start_page(router: &Router) -> String {
    let request = common::request_to("GET", "/login")
        .body(Body::empty())
        .expect("request");
    let (status, headers, body) = common::send_raw(router, request).await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers.contains_key(header::ETAG));
    let html = String::from_utf8(body.to_vec()).expect("text");
    let from = html.find("<html").expect("the document");
    let length = html[from..].find('>').expect("its tag");
    html[from..=from + length].to_owned()
}

#[tokio::test]
async fn the_choice_is_kept_checked_and_written_into_the_start_page() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let (_, settings) = get_json(&router, SETTINGS).await;
    assert_eq!(settings["interface_theme"], "system");
    assert_eq!(settings["interface_palette"], "design");
    assert!(!start_page(&router).await.contains("data-server"));

    let (status, body) = save(
        &router,
        json!({ "interface_theme": "oled", "interface_palette": "ocean" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let page = start_page(&router).await;
    assert!(page.contains(r#"data-server-theme="oled""#), "{page}");
    assert!(page.contains(r#"data-server-palette="ocean""#), "{page}");

    for (patch, code) in [
        (
            json!({ "interface_theme": "neon" }),
            "settings.interface_theme_invalid",
        ),
        (
            json!({ "interface_theme": "midnight-light" }),
            "settings.interface_theme_invalid",
        ),
        (
            json!({ "interface_palette": "" }),
            "settings.interface_palette_invalid",
        ),
    ] {
        let (status, body) = save(&router, patch).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["code"], code);
    }
    assert_eq!(start_page(&router).await, page);

    // A family by its bare name and by one side, with an accent that was once the default.
    for theme in ["nord", "tokyo-night-dark"] {
        let (status, body) = save(
            &router,
            json!({ "interface_theme": theme, "interface_palette": "signal" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let page = start_page(&router).await;
        assert!(
            page.contains(&format!(r#"data-server-theme="{theme}""#)),
            "{page}"
        );
        assert!(page.contains(r#"data-server-palette="signal""#), "{page}");
    }
}

/// The two names a settings backup leaves on an empty installation.
async fn restored(bundle: &Value) -> (Value, Value) {
    let directory = tempfile::tempdir().expect("tempdir");
    let target = test_harness(directory.path()).await;
    let (status, answer) = post_json_strict(
        &target.router,
        "/api/v1/settings/import",
        json!({ "bundle": bundle, "passphrase": null }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    // The restore replaced the sign-in the test's requests carry, so this reads the document.
    let settings = rd_api_core::settings_store::stored_settings(&target.database)
        .await
        .expect("settings");
    (
        settings.interface_theme.into(),
        settings.interface_palette.into(),
    )
}

#[tokio::test]
async fn a_settings_backup_carries_the_choice_and_an_older_one_gives_the_defaults() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    let (status, body) = save(
        &router,
        json!({ "interface_theme": "contrast", "interface_palette": "amber" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, mut bundle) = post_json_strict(
        &router,
        "/api/v1/settings/export",
        json!({ "include_secrets": false, "passphrase": null }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{bundle}");
    assert_eq!(restored(&bundle).await, (json!("contrast"), json!("amber")));

    let document = bundle["settings"].as_object_mut().expect("the document");
    assert!(document.remove("interface_theme").is_some());
    assert!(document.remove("interface_palette").is_some());
    assert_eq!(restored(&bundle).await, (json!("system"), json!("design")));
}
