//! An event is sent to the credentials that may read what it reports (RD-1660-03).

use std::time::Duration;

use crate::{common, scope_matrix::bearer_holding};

use axum::{
    body::Body,
    http::{StatusCode, header},
};
use http_body_util::BodyExt;
use rd_core::{EventEnvelope, EventKind};
use serde_json::json;
use tower::ServiceExt;

const PASSWORD: &str = "correct-horse-battery";
/// Sent last and to every subscriber, so what came before it is all that comes.
const WITNESS: &str = "event: download.progress";
const WITHIN: Duration = Duration::from_secs(10);

async fn request(
    router: &axum::Router,
    uri: &str,
    credential: &(header::HeaderName, String),
) -> axum::response::Response {
    let request = common::request_to("GET", uri)
        .header(credential.0.clone(), &credential.1)
        .body(Body::empty())
        .expect("request");
    router.clone().oneshot(request).await.expect("response")
}

/// What the stream sends up to and including the witness.
async fn until_witness(body: &mut Body) -> String {
    let mut sent = Vec::new();
    tokio::time::timeout(WITHIN, async {
        while !String::from_utf8_lossy(&sent).contains(WITNESS) {
            let frame = body.frame().await.expect("an open stream").expect("frame");
            if let Some(data) = frame.data_ref() {
                sent.extend_from_slice(data);
            }
        }
    })
    .await
    .expect("the witness arrives");
    String::from_utf8(sent).expect("text")
}

/// `reconnect.changed` and `GET /api/v1/reconnect` tell the same thing, so they ask for the same
/// area: whoever reads the one is sent the other.
#[tokio::test]
async fn a_reconnect_is_announced_to_whoever_may_read_it() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = common::auth_harness(directory.path()).await;
    let router = &harness.router;

    let tokens: [(&str, &[&str], bool); 7] = [
        ("read", &["api:read"], false),
        ("intake", &["api:intake"], false),
        ("queue", &["api:queue"], false),
        ("config", &["api:config"], false),
        ("read-secrets", &["api:read", "api:secrets"], false),
        ("admin", &["api:admin"], true),
        ("everything", &["api:*"], true),
    ];
    let mut credentials = Vec::new();
    for (label, scopes, may_read) in tokens {
        let bearer = bearer_holding(&harness.database, label, scopes).await;
        let credential = (header::AUTHORIZATION, format!("Bearer {bearer}"));
        credentials.push((label, credential, may_read));
    }
    let session = common::sign_in(router, PASSWORD).await;
    let credential = (header::COOKIE, format!("rd_session={session}"));
    credentials.push(("session", credential, true));

    for (label, credential, may_read) in credentials {
        let status = request(router, "/api/v1/reconnect", &credential)
            .await
            .status();
        assert_eq!(status == StatusCode::OK, may_read, "{label}: {status}");

        let stream = request(router, "/api/v1/events", &credential).await;
        assert_eq!(stream.status(), StatusCode::OK, "{label}");
        let mut stream = stream.into_body();
        harness.database.broadcast(EventEnvelope::new(
            EventKind::ReconnectChanged,
            json!({
                "success": true,
                "old_address": "203.0.113.7",
                "new_address": "203.0.113.8",
                "error": null,
            }),
        ));
        harness.database.broadcast(EventEnvelope::new(
            EventKind::DownloadProgress,
            json!({ "download_id": "a" }),
        ));
        let sent = until_witness(&mut stream).await;
        assert_eq!(
            sent.contains("event: reconnect.changed"),
            may_read,
            "{label}: {sent}"
        );
        assert_eq!(sent.contains("203.0.113.8"), may_read, "{label}: {sent}");
    }
}
