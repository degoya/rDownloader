//! #66: a watched folder may start the links of a dropped container once they are checked.
//!
//! A stand-in for a multihoster's plugin answers the check by what the link's name says, or not
//! before the test lets it; its hoster has a name that exists nowhere, so no check can reach a real
//! server. The containers are the four formats a watched folder takes; the DLC and
//! the CCF go through the test's own decryption service.

use std::{path::PathBuf, sync::Arc, time::Duration};

use async_trait::async_trait;
use rd_core::{AccountId, ByteCount, Failure, FailureKind, LinkStatus, PluginLinkCheck};
use rd_plugin_api::{
    AccountStatus, CheckRequest, ResolveRequest, ResolvedDownload, Resolver, ResolverMetadata,
};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use url::Url;

use crate::common::{self, Harness, get_json, post_json};

/// Longer than a file takes to settle and be checked, for a runner under load.
const TAKES: Duration = Duration::from_secs(25);
const HOST: &str = "files.hoster.test";
const PROVIDER: &str = "testdebrid";
const FORMATS: [&str; 4] = ["dlc", "ccf", "rsdf", "rdlinks"];

/// Links whose name says `gone` are offline and `unsure` unknown; one that says `slow` is not
/// answered before `hold` has a permit. All others are online.
struct Hoster {
    metadata: ResolverMetadata,
    hold: Arc<Semaphore>,
}

#[async_trait]
impl Resolver for Hoster {
    fn metadata(&self) -> &ResolverMetadata {
        &self.metadata
    }

    fn matches(&self, url: &Url) -> bool {
        url.host_str() == Some(HOST)
    }

    async fn check_account(&self, _account_id: AccountId) -> Result<AccountStatus, Failure> {
        Ok(AccountStatus {
            valid: true,
            premium: true,
            label: Vec::new(),
            traffic_left: None,
            traffic_used: None,
        })
    }

    async fn resolve(&self, _request: ResolveRequest) -> Result<ResolvedDownload, Failure> {
        Err(Failure::new(FailureKind::Permanent, "nothing to download"))
    }

    async fn check(&self, request: CheckRequest) -> Result<Vec<PluginLinkCheck>, Failure> {
        let mut answers = Vec::new();
        for url in request.urls {
            if url.path().contains("slow") {
                self.hold.acquire().await.expect("never closed").forget();
            }
            let status = match url.path() {
                path if path.contains("gone") => LinkStatus::Offline,
                path if path.contains("unsure") => LinkStatus::Unknown,
                _ => LinkStatus::Online,
            };
            answers.push(PluginLinkCheck {
                status,
                file_name: url
                    .path_segments()
                    .and_then(Iterator::last)
                    .map(str::to_owned),
                size: ByteCount::new(4096).ok(),
                url,
            });
        }
        Ok(answers)
    }

    async fn hosters(&self, _account_id: AccountId) -> Result<Vec<String>, Failure> {
        Ok(vec![HOST.to_owned()])
    }
}

pub(crate) fn link(name: &str) -> String {
    format!("https://{HOST}/{name}.rar")
}

/// A service whose queue starts nothing, with the stand-in installed.
pub(crate) async fn service(directory: &std::path::Path, hold: &Arc<Semaphore>) -> Harness {
    let harness = common::parked_harness(directory).await;
    harness
        .scheduler
        .resolvers()
        .install_for_tests(vec![Arc::new(Hoster {
            metadata: ResolverMetadata {
                plugin_id: "019d0000-0000-7000-8000-000000171004".parse().expect("id"),
                name: PROVIDER.to_owned(),
                version: "1.0.0".to_owned(),
                provider_slug: PROVIDER.to_owned(),
                domains: Vec::new(),
                max_concurrent_downloads: 1,
                max_chunks_per_file: None,
                requires_account: true,
            },
            hold: Arc::clone(hold),
        })]);
    // There already after a restart.
    let accounts = harness.database.list_accounts().await.expect("accounts");
    if accounts.is_empty() {
        harness
            .database
            .create_account(rd_db::NewAccount {
                label: "stand-in".to_owned(),
                provider: PROVIDER.to_owned(),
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
    harness
        .hotfolders
        .set_poll_interval(Duration::from_millis(100));
    harness
}

/// A watched folder; `start` is its switch, left out of the request when `None`.
async fn watched(harness: &Harness, path: PathBuf, start: Option<bool>) -> PathBuf {
    let mut folder = json!({
        "name": "inbox",
        "executor": { "kind": "daemon" },
        "path": path.display().to_string(),
        "recursive": false,
        "category_id": null,
        "import_mode": "review",
        "processed_path": "processed",
        "failed_path": "failed",
        "enabled": true,
    });
    if let Some(start) = start {
        folder["start_containers"] = json!(start);
    }
    let (status, body) = post_json(&harness.router, "/api/v1/hotfolders", folder).await;
    assert!(status.is_success(), "{body}");
    path
}

/// The queue's sources, sorted.
pub(crate) async fn queue(harness: &Harness) -> Vec<String> {
    let (_, rows) = get_json(&harness.router, "/api/v1/downloads").await;
    let mut sources: Vec<String> = rows
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| row["source"].as_str().map(str::to_owned))
        .collect();
    sources.sort();
    sources
}

pub(crate) async fn queued(harness: &Harness, expected: &[String]) {
    let mut expected = expected.to_vec();
    expected.sort();
    let expected = &expected;
    common::eventually_ok(TAKES, "the queue never held these links", || async move {
        let found = queue(harness).await;
        (found == *expected)
            .then_some(())
            .ok_or(format!("{found:?}"))
    })
    .await;
}

/// The LinkGrabber's link with this address, in this state.
pub(crate) async fn waits(harness: &Harness, url: &str, state: &str) -> Value {
    let what = format!("{url} never waited as {state}");
    common::eventually_ok(TAKES, &what, || async move {
        let (_, links) = get_json(&harness.router, "/api/v1/collector/candidates").await;
        let found = links
            .as_array()
            .into_iter()
            .flatten()
            .find(|link| link["url"] == url && link["state"] == state)
            .cloned();
        found.ok_or(links)
    })
    .await
}

/// Every format: the online link starts; an offline one, one nobody could check and one that
/// points at this machine stay in the LinkGrabber, the last two with their reason.
#[tokio::test]
async fn the_online_links_of_every_format_start_and_the_rest_waits() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = service(directory.path(), &Arc::new(Semaphore::new(0))).await;
    let (server, _) = common::decryption_service().await;
    common::use_decryption_service(&harness.router, &server).await;
    harness
        .hotfolders
        .set_poll_interval(Duration::from_millis(100));
    let inbox = watched(&harness, directory.path().join("inbox"), Some(true)).await;

    let mut started = Vec::new();
    for format in FORMATS {
        let links = [
            link(&format!("{format}-good")),
            link(&format!("{format}-gone")),
            link(&format!("{format}-unsure")),
            format!("http://127.0.0.1:9/{format}.bin"),
        ];
        started.push(links[0].clone());
        std::fs::write(
            inbox.join(format!("{format}-release.{format}")),
            common::container_with(format, &links),
        )
        .expect("drop");
    }
    queued(&harness, &started).await;
    for format in FORMATS {
        waits(&harness, &link(&format!("{format}-gone")), "offline").await;
        let unsure = waits(&harness, &link(&format!("{format}-unsure")), "unsupported").await;
        assert!(unsure["error_code"].is_string(), "{unsure}");
    }
    let (_, links) = get_json(&harness.router, "/api/v1/collector/candidates").await;
    let own: Vec<&Value> = links
        .as_array()
        .expect("links")
        .iter()
        .filter(|link| link["error_code"] == "collector.check_internal_address")
        .collect();
    assert_eq!(own.len(), FORMATS.len(), "{links}");

    // Dropped again: its online link is a duplicate now and does not start a second time.
    let again = [link("rsdf-good"), link("fresh-good")];
    std::fs::write(
        inbox.join("again.rsdf"),
        common::container_with("rsdf", &again),
    )
    .expect("drop");
    started.push(again[1].clone());
    queued(&harness, &started).await;
    waits(&harness, &again[0], "duplicate").await;
    harness.hotfolders.shutdown().await;
}

/// Without the switch everything waits, as it always did.
#[tokio::test]
async fn without_the_switch_nothing_starts() {
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = service(directory.path(), &Arc::new(Semaphore::new(0))).await;
    let inbox = watched(&harness, directory.path().join("inbox"), None).await;
    let good = link("good");
    std::fs::write(
        inbox.join("release.rsdf"),
        common::container_with("rsdf", std::slice::from_ref(&good)),
    )
    .expect("drop");
    waits(&harness, &good, "online").await;
    // Longer than the busy pause of a folder that starts them.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(queue(&harness).await.is_empty());
    waits(&harness, &good, "online").await;
    harness.hotfolders.shutdown().await;
}

/// While a check hangs nothing of its container starts, not even its link that was found online;
/// once it is over, the online links do. A second container is checked and started meanwhile.
#[tokio::test]
async fn a_hanging_check_holds_its_container_back_until_it_is_over() {
    let hold = Arc::new(Semaphore::new(0));
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = service(directory.path(), &hold).await;
    let inbox = watched(&harness, directory.path().join("inbox"), Some(true)).await;
    let (first, slow) = (link("first"), link("slow"));
    std::fs::write(
        inbox.join("one.rdlinks"),
        common::container_with("rdlinks", &[first.clone(), slow.clone()]),
    )
    .expect("drop");
    waits(&harness, &slow, "checking").await;
    let second = link("second");
    std::fs::write(
        inbox.join("two.rdlinks"),
        common::container_with("rdlinks", std::slice::from_ref(&second)),
    )
    .expect("drop");
    queued(&harness, std::slice::from_ref(&second)).await;
    // Longer than the busy pause, after which the held container would be asked for again.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(
        queue(&harness).await,
        std::slice::from_ref(&second),
        "a link started before its container's check was over"
    );

    hold.add_permits(1);
    queued(&harness, &[first, slow, second]).await;
    harness.hotfolders.shutdown().await;
}

/// Links of two containers in one package, as a LinkFilter rule or a hand puts them there: the
/// package is refused while the second container is still being checked, and the first one's link
/// starts afterwards all the same.
#[tokio::test]
async fn a_package_another_container_still_holds_is_asked_for_again() {
    let hold = Arc::new(Semaphore::new(0));
    let directory = tempfile::tempdir().expect("tempdir");
    let harness = service(directory.path(), &hold).await;
    let inbox = watched(&harness, directory.path().join("inbox"), Some(true)).await;
    let (first, second) = (link("slow-first"), link("slow-second"));
    let mut rows = Vec::new();
    // One after the other, so that the first is the first to be answered.
    for (file, url) in [("one.rdlinks", &first), ("two.rdlinks", &second)] {
        std::fs::write(
            inbox.join(file),
            common::container_with("rdlinks", std::slice::from_ref(url)),
        )
        .expect("drop");
        rows.push(waits(&harness, url, "checking").await);
    }
    let (status, body) = post_json(
        &harness.router,
        "/api/v1/collector/candidates/move",
        json!({ "ids": [rows[1]["id"]], "package_id": rows[0]["package_id"] }),
    )
    .await;
    assert!(status.is_success(), "{body}");

    hold.add_permits(1);
    waits(&harness, &first, "online").await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(queue(&harness).await.is_empty(), "the package was busy");

    hold.add_permits(1);
    queued(&harness, &[first, second]).await;
    harness.hotfolders.shutdown().await;
}

/// A restart during the check: the links are there, with the reason, and nothing starts by itself.
#[tokio::test]
async fn a_restart_during_the_check_leaves_the_links_in_the_linkgrabber() {
    let hold = Arc::new(Semaphore::new(0));
    let directory = tempfile::tempdir().expect("tempdir");
    let slow = link("slow");
    {
        let harness = service(directory.path(), &hold).await;
        let inbox = watched(&harness, directory.path().join("inbox"), Some(true)).await;
        std::fs::write(
            inbox.join("release.rsdf"),
            common::container_with("rsdf", std::slice::from_ref(&slow)),
        )
        .expect("drop");
        waits(&harness, &slow, "checking").await;
        harness.link_check.shutdown();
        harness.hotfolders.shutdown().await;
    }

    // A lock of its own: the check of the service before still waits at the first one, as nothing
    // ends its tasks here, and must never be answered.
    let harness = service(directory.path(), &Arc::new(Semaphore::new(1))).await;
    harness
        .database
        .recover_interrupted()
        .await
        .expect("the start's recovery");
    let link = waits(&harness, &slow, "unsupported").await;
    assert_eq!(link["error_code"], "collector.check_interrupted", "{link}");
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(
        queue(&harness).await.is_empty(),
        "an unconfirmed link started by itself"
    );
    harness.hotfolders.shutdown().await;
}
