//! RD-1540-02 over MCP: `set_account_order` puts the accounts in a new order as
//! `PUT /api/v1/accounts/order` does, and refuses an order that leaves one out with the route's
//! code, changing nothing.

use serde_json::json;

use super::{API_BEARER, envelope, handshake, installation_parts, ok};

async fn order(database: &rd_db::Database) -> Vec<String> {
    database
        .list_accounts()
        .await
        .expect("accounts")
        .into_iter()
        .map(|account| account.id.to_string())
        .collect()
}

#[tokio::test]
async fn the_account_order_is_set_over_mcp_like_over_rest() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, database) = installation_parts(directory.path()).await;
    for label in ["Real-Debrid", "AllDebrid"] {
        database
            .create_account(rd_db::NewAccount {
                provider: "plugin-went-away".to_owned(),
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
    }
    let before = order(&database).await;
    assert!(before.len() >= 2, "{before:?}");
    let session = handshake(&router, API_BEARER).await;

    let short = &before[1..];
    let refused = envelope(
        &router,
        API_BEARER,
        &session,
        "set_account_order",
        &json!({ "account_ids": short }),
    )
    .await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let text = refused["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(text.contains("account.order_incomplete"), "{refused}");
    assert_eq!(order(&database).await, before, "nothing changed");

    let reversed: Vec<String> = before.iter().rev().cloned().collect();
    let answered = ok(
        &router,
        &session,
        "set_account_order",
        json!({ "account_ids": reversed }),
    )
    .await;
    assert_eq!(answered[0]["id"], reversed[0].as_str(), "{answered}");
    assert_eq!(order(&database).await, reversed);
}
