//! Ending the setup wizard (audit 2026-11-25, TST-7): the flag a fresh installation's interface
//! asks for, kept over a restart.

use crate::common;

use axum::http::StatusCode;
use common::{get_json, post_json, test_router};

async fn completed(router: &axum::Router) -> bool {
    let (status, body) = get_json(router, "/api/v1/setup/status").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["wizard_completed"].as_bool().expect("a flag")
}

#[tokio::test]
async fn the_wizard_is_over_once_it_was_completed_and_stays_so() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = test_router(directory.path()).await;
    assert!(!completed(&router).await, "a fresh installation asks");

    let (status, body) = post_json(&router, "/api/v1/setup/complete", serde_json::json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["code"], "setup.wizard_completed", "{body}");
    assert!(completed(&router).await);

    let restarted = test_router(directory.path()).await;
    assert!(completed(&restarted).await, "kept over a restart");
}

/// Completing the setup is the administrator's: an installation with a login refuses anybody else.
#[tokio::test]
async fn nobody_completes_the_wizard_without_signing_in() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = common::auth_harness(directory.path()).await.router;
    let (status, body) = post_json(&router, "/api/v1/setup/complete", serde_json::json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

const PASSWORD: &str = "correct-horse-battery";

/// The first password with `timezone`, then the zone the installation runs in.
async fn zone_after_setup(harness: &common::Harness, timezone: serde_json::Value) -> String {
    let (status, body) = post_json(
        &harness.router,
        "/api/v1/auth/setup",
        serde_json::json!({ "password": PASSWORD, "timezone": timezone }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    zone(harness).await
}

async fn zone(harness: &common::Harness) -> String {
    rd_api_core::settings_store::stored_settings(&harness.database)
        .await
        .expect("settings")
        .bandwidth_timezone
}

/// The first setup takes the zone the person's browser named (RD-1650-19); without one, or with
/// one this service does not know, the default stays and the setup goes through.
#[tokio::test]
async fn the_first_setup_takes_a_time_zone_the_service_knows() {
    for (sent, expected) in [
        (serde_json::json!("America/New_York"), "America/New_York"),
        (
            serde_json::json!("Mars/Olympus_Mons"),
            rd_core::DEFAULT_BANDWIDTH_TIMEZONE,
        ),
        (serde_json::Value::Null, rd_core::DEFAULT_BANDWIDTH_TIMEZONE),
    ] {
        let directory = tempfile::tempdir().expect("tempdir");
        let harness = common::auth_harness(directory.path()).await;
        assert_eq!(zone_after_setup(&harness, sent.clone()).await, expected);
        // A second setup is refused, and with it its zone.
        let (status, _) = post_json(
            &harness.router,
            "/api/v1/auth/setup",
            serde_json::json!({ "password": PASSWORD, "timezone": "Asia/Tokyo" }),
        )
        .await;
        assert!(!status.is_success(), "{sent}");
        assert_eq!(zone(&harness).await, expected, "{sent}");
    }
}

/// An installation that was set up before keeps its zone, also when its first password is only
/// set now: it had run without a login, say.
#[tokio::test]
async fn an_existing_installation_keeps_its_time_zone() {
    // One that has its storage root, one whose wizard ended, one whose zone was chosen.
    for sign in ["root", "wizard", "zone"] {
        let directory = tempfile::tempdir().expect("tempdir");
        let harness = common::auth_harness(directory.path()).await;
        let expected = if sign == "zone" {
            "Europe/Lisbon"
        } else {
            rd_core::DEFAULT_BANDWIDTH_TIMEZONE
        };
        match sign {
            "root" => {
                harness
                    .database
                    .create_storage_root(
                        rd_core::StorageRootId::new(),
                        rd_db::NewStorageRoot {
                            name: "Main".to_owned(),
                            path: directory.path().join("root").display().to_string(),
                            is_default: true,
                            minimum_free_bytes: None,
                        },
                    )
                    .await
                    .expect("root");
            }
            "wizard" => harness
                .database
                .set_setting(
                    "setup.wizard_completed".to_owned(),
                    serde_json::Value::Bool(true),
                )
                .await
                .expect("flag"),
            _ => harness
                .database
                .set_setting(
                    rd_db::SERVICE_SETTINGS_KEY.to_owned(),
                    serde_json::json!({ "bandwidth_timezone": expected }),
                )
                .await
                .expect("settings"),
        }
        assert_eq!(
            zone_after_setup(&harness, serde_json::json!("America/New_York")).await,
            expected,
            "{sign}"
        );
    }
}
