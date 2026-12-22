//! Trackers on the own network, over REST (RD-1620-15).

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};

use crate::{
    common::{send, test_router},
    torrent::enqueue,
};

/// RD-1620-15: left out by default and said so; the switch counts at once.
#[tokio::test]
async fn a_tracker_on_the_own_network_is_marked_until_it_is_allowed() {
    let directory = tempfile::tempdir_in(".").expect("tempdir");
    let router = test_router(directory.path()).await;
    let id = enqueue(&router).await;
    let uri = format!("/api/v1/downloads/{id}/torrent/trackers");

    let (status, body) = send(
        &router,
        Request::put(&uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"trackers":[{"url":"udp://10.0.0.2:6969/announce"},{"url":"http://1.1.1.1/announce"}]}"#,
            ))
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["trackers"][0]["blocked"], "local_network", "{body}");
    assert!(body["trackers"][1]["blocked"].is_null(), "{body}");

    let read = || {
        Request::get("/api/v1/settings")
            .body(Body::empty())
            .expect("request")
    };
    let (_, mut settings) = send(&router, read()).await;
    assert_eq!(settings["torrent_local_trackers_allowed"], false);
    settings["torrent_local_trackers_allowed"] = true.into();
    let (status, body) = send(
        &router,
        Request::put("/api/v1/settings")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(settings.to_string()))
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, body) = send(
        &router,
        Request::get(&uri).body(Body::empty()).expect("request"),
    )
    .await;
    assert!(body["trackers"][0]["blocked"].is_null(), "{body}");
}
