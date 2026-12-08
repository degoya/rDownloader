//! Changing and deleting a provider account (audit 2026-11-25, TST-7). Creating one, its test and
//! its credentials' way into a backup have suites of their own.

use crate::common;

use axum::http::StatusCode;
use common::{delete_json, get_json, patch_json, put_json, test_harness};
use serde_json::{Value, json};

/// A provider no installed plugin knows: an account keeps working as a row after its plugin went.
const PROVIDER: &str = "plugin-went-away";

fn account(label: &str) -> Value {
    json!({
        "provider": PROVIDER,
        "label": label,
        "username": "somebody",
        "secret": null,
        "cookies": null,
        "clear_secret": false,
        "clear_cookies": false,
        "proxy_profile_id": null,
        "enabled": true,
    })
}

#[tokio::test]
async fn an_account_is_changed_keeps_its_secret_and_is_deleted_with_it() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    let router = &harness.router;
    let secret_ref = harness
        .secrets
        .put_string("kept-account-secret".to_owned())
        .await
        .expect("vault");
    let id = harness
        .database
        .create_account(rd_db::NewAccount {
            provider: PROVIDER.to_owned(),
            label: "before".to_owned(),
            username: None,
            credential_mode: None,
            secret_ref: Some(secret_ref),
            cookie_ref: None,
            proxy_profile_id: None,
            enabled: true,
        })
        .await
        .expect("account")
        .id;
    let uri = format!("/api/v1/accounts/{id}");

    // Without a secret in the request the stored one stays, and no answer carries it.
    let mut changed = account("after");
    changed["enabled"] = json!(false);
    let (status, body) = put_json(router, &uri, changed).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["label"], "after", "{body}");
    assert_eq!(body["username"], "somebody", "{body}");
    assert_eq!(body["enabled"], false, "{body}");
    assert_eq!(body["has_secret"], true, "{body}");
    assert!(!body.to_string().contains("kept-account-secret"), "{body}");

    let mut cleared = account("after");
    cleared["clear_secret"] = json!(true);
    let (status, body) = put_json(router, &uri, cleared).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["has_secret"], false, "{body}");

    let (status, body) = delete_json(router, &uri).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["code"], "account.deleted", "{body}");
    let (_, accounts) = get_json(router, "/api/v1/accounts").await;
    assert_eq!(accounts, json!([]));

    let (status, body) = delete_json(router, &uri).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["code"], "account.not_found", "{body}");
}

/// RD-1540-02: `PUT /api/v1/accounts/order` sets the list's order; an order that leaves an
/// account out or names one that does not exist is refused with its code and changes nothing.
#[tokio::test]
async fn the_account_order_is_set_whole_and_a_wrong_one_changes_nothing() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    let router = &harness.router;
    let mut ids = Vec::new();
    for label in ["Real-Debrid", "AllDebrid"] {
        let created = harness
            .database
            .create_account(rd_db::NewAccount {
                provider: PROVIDER.to_owned(),
                label: label.to_owned(),
                username: None,
                credential_mode: None,
                secret_ref: None,
                cookie_ref: None,
                proxy_profile_id: None,
                enabled: true,
            })
            .await
            .expect("account");
        ids.push(created.id.to_string());
    }
    let listed = || async {
        let (status, body) = get_json(router, "/api/v1/accounts").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body.as_array()
            .expect("list")
            .iter()
            .map(|account| account["id"].as_str().expect("id").to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(listed().await, ids, "the order they were added in");

    for (order, code) in [
        (json!([ids[1]]), "account.order_incomplete"),
        (json!([ids[1], ids[0], ids[0]]), "account.order_incomplete"),
        (
            json!([ids[1], ids[0], rd_core::AccountId::new()]),
            "account.order_unknown",
        ),
    ] {
        let (status, body) = put_json(
            router,
            "/api/v1/accounts/order",
            json!({ "account_ids": order }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["code"], code, "{body}");
        assert_eq!(listed().await, ids, "nothing changed");
    }

    let (status, body) = put_json(
        router,
        "/api/v1/accounts/order",
        json!({ "account_ids": [ids[1], ids[0]] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body[0]["id"], ids[1].as_str(), "{body}");
    assert_eq!(body[0]["sort_order"], 0, "{body}");
    assert_eq!(listed().await, vec![ids[1].clone(), ids[0].clone()]);
}

/// RD-1540-03: `multihoster_host_order` names accounts that exist and a host; it is stored as
/// the hoster, and an unknown account or an empty host is refused with its code.
#[tokio::test]
async fn the_order_per_hoster_names_existing_accounts_and_is_stored_by_hoster() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = test_harness(directory.path()).await;
    let router = &harness.router;
    let known = harness
        .database
        .create_account(rd_db::NewAccount {
            provider: PROVIDER.to_owned(),
            label: "Real-Debrid".to_owned(),
            username: None,
            credential_mode: None,
            secret_ref: None,
            cookie_ref: None,
            proxy_profile_id: None,
            enabled: true,
        })
        .await
        .expect("account")
        .id
        .to_string();

    for (order, code) in [
        (
            json!({ "rapidgator.net": [known, rd_core::AccountId::new()] }),
            "settings.host_order_account_unknown",
        ),
        (json!({ " ": [known] }), "settings.host_order_host_empty"),
    ] {
        let (status, body) = patch_json(
            router,
            "/api/v1/settings",
            json!({ "multihoster_host_order": order }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["code"], code, "{body}");
    }

    let (status, body) = patch_json(
        router,
        "/api/v1/settings",
        json!({ "multihoster_host_order": { "WWW.RapidGator.net": [known] } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["multihoster_host_order"],
        json!({ "rapidgator.net": [known] }),
        "{body}"
    );
}
