//! RD-1730-04 (#69): Click'n'Load links start by themselves once they are checked, when the
//! setting is on and the device that hands them over may start downloads. Both ways in: the
//! browser extension's route and the desktop agent's batch. The stand-in hoster is the one of the
//! watched folders, whose rule this is.

use std::{sync::Arc, time::Duration};

use axum::http::StatusCode;
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crate::{
    common::{self, CAPTURE_BEARER, Harness, post_with_bearer},
    hotfolder_autostart::{link, queue, queued, service, waits},
};

const EXTENSION: &str = "/api/v1/capture/click-and-load";
const AGENT: &str = "/api/v1/capture/batches";

/// Longer than a started link takes to leave the LinkGrabber once its check is over.
const NOTHING_STARTS: Duration = Duration::from_secs(3);

async fn switch_on(harness: &Harness) {
    let (status, settings) = common::patch_json(
        &harness.router,
        "/api/v1/settings",
        json!({ "click_and_load_autostart": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    // Saving the settings re-reads the login switch, which this harness keeps off by hand.
    harness.state.access.auth.set_disabled(true);
}

/// The token of a device paired with the right to start downloads.
async fn device_that_may_download(harness: &Harness) -> String {
    let (status, paired) = common::post_json(
        &harness.router,
        "/api/v1/capture/pair",
        json!({ "label": "Laptop", "queue_control": true }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{paired}");
    paired["bearer"].as_str().expect("a bearer").to_owned()
}

/// Hands `links` over the way `door` does and answers what the service said.
async fn hand_over(harness: &Harness, door: &str, bearer: &str, links: &[String]) -> Value {
    let body = if door == EXTENSION {
        json!({ "urls": links.join("\n"), "source": "https://page.test/release" })
    } else {
        json!({
            "text": links.join("\n"),
            "source": "click_and_load",
            "source_label": "Capture-Agent",
            "sent_by_page": true,
        })
    };
    let (status, answer) = post_with_bearer(&harness.router, door, bearer, body).await;
    assert_eq!(status, StatusCode::CREATED, "{door}: {answer}");
    answer
}

/// The acceptance case, both ways in: what the check finds online starts; offline, unknown,
/// duplicate and internal addresses stay in the LinkGrabber.
#[tokio::test]
async fn with_the_setting_the_online_links_start_and_the_rest_waits() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = service(directory.path(), &Arc::new(Semaphore::new(0))).await;
    switch_on(&harness).await;
    let bearer = device_that_may_download(&harness).await;

    let mut started = Vec::new();
    for (door, name) in [(EXTENSION, "extension"), (AGENT, "agent")] {
        let good = link(&format!("{name}-good"));
        let gone = link(&format!("{name}-gone"));
        let unsure = link(&format!("{name}-unsure"));
        let own = format!("http://127.0.0.1:9/{name}.bin");
        let links = [good.clone(), gone.clone(), unsure.clone(), own.clone()];
        let answer = hand_over(&harness, door, &bearer, &links).await;
        assert_eq!(answer["start_withheld"], false, "{answer}");
        assert_eq!(answer["starts_when_online"], true, "{answer}");
        started.push(good.clone());
        queued(&harness, &started).await;
        waits(&harness, &gone, "offline").await;
        waits(&harness, &unsure, "unsupported").await;
        let (_, waiting) = common::get_json(&harness.router, "/api/v1/collector/candidates").await;
        assert!(
            waiting.as_array().expect("links").iter().any(|link| {
                link["url"] == own.as_str()
                    && link["error_code"] == "collector.check_internal_address"
            }),
            "{waiting}"
        );

        // Sent again, it is a duplicate and does not start a second time.
        let fresh = link(&format!("{name}-fresh"));
        hand_over(&harness, door, &bearer, &[good.clone(), fresh.clone()]).await;
        started.push(fresh);
        queued(&harness, &started).await;
        waits(&harness, &good, "duplicate").await;
    }
}

/// Off, which is the default, everything waits as it always did, whatever the device may do.
#[tokio::test]
async fn without_the_setting_nothing_starts() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = service(directory.path(), &Arc::new(Semaphore::new(0))).await;
    let bearer = device_that_may_download(&harness).await;
    for (door, name) in [(EXTENSION, "extension"), (AGENT, "agent")] {
        let answer = hand_over(&harness, door, &bearer, &[link(name)]).await;
        assert_eq!(answer["start_withheld"], false, "{answer}");
        assert_eq!(answer["starts_when_online"], false, "{answer}");
        waits(&harness, &link(name), "online").await;
    }
    tokio::time::sleep(NOTHING_STARTS).await;
    assert!(queue(&harness).await.is_empty());
}

/// A device paired without `capture:queue` starts nothing by calling its links Click'n'Load; they
/// are taken all the same and the answer says why they wait.
#[tokio::test]
async fn a_device_without_the_right_starts_nothing_and_is_told_so() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = service(directory.path(), &Arc::new(Semaphore::new(0))).await;
    switch_on(&harness).await;
    for (door, name) in [(EXTENSION, "extension"), (AGENT, "agent")] {
        let answer = hand_over(&harness, door, CAPTURE_BEARER, &[link(name)]).await;
        assert_eq!(answer["start_withheld"], true, "{answer}");
        assert_eq!(answer["starts_when_online"], false, "{answer}");
        waits(&harness, &link(name), "online").await;
    }
    tokio::time::sleep(NOTHING_STARTS).await;
    assert!(queue(&harness).await.is_empty());
}

/// The setting is Click'n'Load's alone: another source waits, and so does a batch that names
/// Click'n'Load outside the capture door.
#[tokio::test]
async fn the_setting_starts_no_other_hand_over() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = service(directory.path(), &Arc::new(Semaphore::new(0))).await;
    switch_on(&harness).await;
    let bearer = device_that_may_download(&harness).await;
    for source in ["browser_extension", "browser_download", "clipboard"] {
        let (status, answer) = post_with_bearer(
            &harness.router,
            AGENT,
            &bearer,
            json!({ "text": link(source), "source": source, "sent_by_page": true }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        waits(&harness, &link(source), "online").await;
    }
    let (status, answer) = post_with_bearer(
        &harness.router,
        "/api/v1/collector/batches",
        common::API_BEARER,
        json!({ "text": link("api"), "source": "click_and_load", "sent_by_page": true }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    waits(&harness, &link("api"), "online").await;
    tokio::time::sleep(NOTHING_STARTS).await;
    assert!(queue(&harness).await.is_empty());
}

/// A `rdownloader://` link, as the agent hands it over: recorded as Click'n'Load, so every rule for
/// that source still applies, but no page's request, so the setting does not start it and no
/// right is missing. An agent from before the setting sends its Click'n'Load the same way.
#[tokio::test]
async fn a_scheme_link_waits_with_the_setting_on() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = service(directory.path(), &Arc::new(Semaphore::new(0))).await;
    switch_on(&harness).await;
    let able = device_that_may_download(&harness).await;
    for (name, bearer) in [("able", able.as_str()), ("unable", CAPTURE_BEARER)] {
        let (status, answer) = post_with_bearer(
            &harness.router,
            AGENT,
            bearer,
            json!({
                "text": link(name),
                "source": "click_and_load",
                "source_label": "Capture-Agent",
            }),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        assert_eq!(answer["batch"]["source"], "click_and_load", "{answer}");
        assert_eq!(answer["start_withheld"], false, "{answer}");
        assert_eq!(answer["starts_when_online"], false, "{answer}");
        waits(&harness, &link(name), "online").await;
    }
    tokio::time::sleep(NOTHING_STARTS).await;
    assert!(queue(&harness).await.is_empty());
}

/// `rd_cnl::pace::MAX_HAND_OVERS`.
const HAND_OVERS: usize = 30;

/// The setting widens neither the pace nor who may hand over: past the allowance a good package
/// is refused, a request without a capture token always is, and nothing starts. The pace is the
/// process's own, and nextest gives every test one.
#[tokio::test]
async fn the_pace_and_the_token_hold_with_the_setting_on() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = service(directory.path(), &Arc::new(Semaphore::new(0))).await;
    switch_on(&harness).await;
    let bearer = device_that_may_download(&harness).await;
    let good = json!({ "urls": link("good") });
    for stranger in ["not-a-token", common::API_BEARER] {
        let (status, _) =
            post_with_bearer(&harness.router, EXTENSION, stranger, good.clone()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{stranger}");
    }
    for package in 0..HAND_OVERS {
        let (status, body) = post_with_bearer(
            &harness.router,
            EXTENSION,
            &bearer,
            json!({ "urls": "no link here" }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{package}: {body}");
    }
    let (status, body) = post_with_bearer(&harness.router, EXTENSION, &bearer, good).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["code"], "cnl.rate_limited");
    let (_, links) = common::get_json(&harness.router, "/api/v1/collector/candidates").await;
    assert_eq!(links, json!([]), "nothing was taken");
    assert!(queue(&harness).await.is_empty());
}
