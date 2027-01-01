//! A tool call is audited with the address it came from (RD-1760-02).

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};

use super::super::{INITIALIZE, extract_json, mcp_request, send_text, settings_audit};
use crate::common;

const PEER: &str = "192.0.2.7";

/// The MCP request of a signed-in browser at [`PEER`].
fn from_a_browser(cookie: &str, session: Option<&str>, body: &str) -> Request<Body> {
    let mut request = mcp_request(None, session, body);
    let cookie = format!("rd_session={cookie}").parse().expect("cookie");
    request.headers_mut().insert(header::COOKIE, cookie);
    let peer = std::net::SocketAddr::new(PEER.parse().expect("address"), 50_000);
    request.extensions_mut().insert(ConnectInfo(peer));
    request
}

#[tokio::test]
async fn a_change_refused_over_mcp_is_audited_with_the_callers_address() {
    use tower::ServiceExt;

    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::auth_harness(directory.path()).await;
    let cookie = common::sign_in(&harness.router, "correct-horse-battery").await;
    let opened = harness
        .router
        .clone()
        .oneshot(from_a_browser(&cookie, None, INITIALIZE))
        .await
        .expect("response");
    assert_eq!(opened.status(), StatusCode::OK);
    let session = opened.headers()["mcp-session-id"].to_str().expect("id");
    let ready = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    let (status, ..) = send_text(
        &harness.router,
        from_a_browser(&cookie, Some(session), ready),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": "update_settings", "arguments": { "patch": { "admin_login_disabled": true } } }
    })
    .to_string();
    let (status, kind, body) = send_text(
        &harness.router,
        from_a_browser(&cookie, Some(session), &call),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let answer = extract_json(&kind, &body);
    assert!(
        answer.to_string().contains("auth.confirmation_required"),
        "{answer}"
    );
    let records = settings_audit(&harness.database).await;
    let newest = records.first().expect("the refusal is audited");
    assert_eq!(newest["outcome"], "failure", "{newest}");
    assert_eq!(newest["client_address"], PEER, "{newest}");
}
