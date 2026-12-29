//! RD-1590-01 over MCP: `preview_account_import` answers what the preview route answers, without
//! a password, and a damaged file with the route's code. There is no tool that takes accounts
//! over (owner, 2026-12-15).

use base64::{Engine, engine::general_purpose::STANDARD};
use rd_api_admin::account_import::seal_account_file;
use rd_provider_registry::{
    CredentialKind, DynamicProvider, ProviderKind, ProviderSource, ProviderSpec, SecretFilledBy,
    SecretSlot, TransferAuth, replace_dynamic,
};
use serde_json::json;

use super::{API_BEARER, envelope, handshake, installation, ok, refused_with};

/// The password of every account in the file; nothing the tool answers may hold it.
const PASSWORD: &str = "rd-1590-01-mcp-canary-93b0c4";

fn rapidgator() -> DynamicProvider {
    DynamicProvider {
        plugin_id: "plugin-rapidgator".to_owned(),
        spec: ProviderSpec {
            slug: "rapidgator".to_owned(),
            display_name: "Test rapidgator".to_owned(),
            kind: ProviderKind::Hoster,
            credentials: CredentialKind::UsernamePassword,
            username_required: true,
            transfer_auth: TransferAuth::None,
            secrets: vec![SecretSlot {
                reference: "rapidgator_secret".to_owned(),
                domains: vec!["api.rapidgator.example.invalid".to_owned()],
                mode: None,
                filled_by: SecretFilledBy::Person,
                requests_per_second: None,
            }],
            request_domains: vec!["rapidgator.example.invalid".to_owned()],
            session_token: None,
            cookie_scope: None,
            match_hosts: vec!["rapidgator.example.invalid".to_owned()],
            host_aliases: Vec::new(),
            source: ProviderSource::Plugin,
            plugin_id: Some("plugin-rapidgator".to_owned()),
            plugin_version: Some("1.0.0".to_owned()),
        },
    }
}

#[tokio::test]
async fn the_preview_is_a_tool_and_never_answers_with_a_password() {
    let directory = tempfile::tempdir().expect("tempdir");
    let router = installation(directory.path()).await;
    let refused = replace_dynamic(vec![rapidgator()]);
    assert!(refused.is_empty(), "{refused:?}");
    let session = handshake(&router, API_BEARER).await;
    let file = seal_account_file(
        json!({
            "rapidgator.net": [{
                "hoster": "rapidgator.net", "user": "user1@example.invalid",
                "password": PASSWORD, "enabled": true, "properties": { "cookies": PASSWORD }
            }],
            "unknown.example.invalid": [{ "user": "user2@example.invalid", "password": PASSWORD }]
        })
        .to_string()
        .as_bytes(),
    );

    let arguments = json!({ "content": STANDARD.encode(&file), "file_name": "accounts.ejs" });
    let raw = envelope(
        &router,
        API_BEARER,
        &session,
        "preview_account_import",
        &arguments,
    )
    .await;
    assert!(!raw.to_string().contains(PASSWORD), "{raw}");
    let answer = ok(&router, &session, "preview_account_import", arguments).await;
    let entries = answer["entries"].as_array().expect("entries");
    assert_eq!(entries.len(), 2, "{answer}");
    assert_eq!(entries[0]["provider"], "rapidgator", "{answer}");
    assert_eq!(entries[0]["username"], "user1@example.invalid");
    assert_eq!(entries[0]["status"], "importable");
    assert_eq!(entries[1]["status"], "no_provider");

    let mut damaged = file.clone();
    // CBC: a byte flipped in the last block but one flips the same byte of the last plain
    // block, here its padding length, which then names more than a block.
    let at = damaged.len() - 17;
    damaged[at] ^= 0x33;
    let code = refused_with(
        &router,
        &session,
        "preview_account_import",
        json!({ "content": STANDARD.encode(&damaged) }),
    )
    .await;
    assert_eq!(code, "account_import.padding_invalid");

    // The take-over is the interface's alone: no tool reaches its route.
    assert!(
        !rd_api_mcp::TOOL_POLICY
            .iter()
            .any(|tool| tool.path == "/api/v1/accounts/import"),
        "a tool takes accounts over"
    );
}
