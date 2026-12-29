//! A link check that got no answer is asked again, and one that got any answer is not
//! (RD-1740-07).

use std::{sync::atomic::Ordering, time::Duration};

use rd_core::{AccountId, LinkCheckResult, LinkStatus};

use super::tests::{Hoster, Plugin, SILENT, count, links, service};
use crate::native::{ResolverService, host::with_send_timeout};

/// The hoster that answers `answer`, asked about `links` with the tries but without their pauses.
async fn installed(
    directory: &std::path::Path,
    answer: fn(usize) -> Option<u16>,
) -> (Hoster, ResolverService, std::sync::Arc<Plugin>) {
    let hoster = Hoster::start(answer).await;
    let (service, plugin) = service(directory, &hoster, Vec::new()).await;
    service.set_check_pauses(&[Duration::ZERO; 2]);
    (hoster, service, plugin)
}

async fn without_account(
    service: &ResolverService,
    plugin: &Plugin,
    asked: usize,
) -> Vec<LinkCheckResult> {
    with_send_timeout(
        Duration::from_millis(500),
        service.check_without_account(plugin.metadata.plugin_id, links(asked)),
    )
    .await
}

async fn with_account(service: &ResolverService, asked: usize) -> Vec<LinkCheckResult> {
    let account: AccountId = service.database.list_accounts().await.expect("accounts")[0].id;
    with_send_timeout(
        Duration::from_millis(500),
        service.check(account, links(asked)),
    )
    .await
    .expect("the plugin answers for every link")
}

#[tokio::test]
async fn a_hoster_silent_for_a_moment_is_asked_again() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (hoster, service, plugin) = installed(directory.path(), |number| {
        Some(if number <= 2 { SILENT } else { 200 })
    })
    .await;

    let results = without_account(&service, &plugin, 30).await;

    assert_eq!(count(&results, LinkStatus::Online), 30, "{results:?}");
    assert_eq!(hoster.requests().len(), 32, "one request a silent try");
}

#[tokio::test]
async fn a_hoster_that_stays_silent_is_asked_three_times() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (hoster, service, plugin) = installed(directory.path(), |_| Some(SILENT)).await;

    let results = without_account(&service, &plugin, 30).await;

    assert_eq!(count(&results, LinkStatus::Unknown), 30, "{results:?}");
    assert_eq!(hoster.requests().len(), 3);
}

/// A refusal, an overload and a page that says nothing are answers.
#[tokio::test]
async fn an_answer_that_leaves_it_open_is_not_asked_for_again() {
    for status in [403, 503] {
        let directory = tempfile::tempdir().expect("tempdir");
        let hoster = Hoster::start(if status == 403 {
            |_| Some(403)
        } else {
            |_| Some(503)
        })
        .await;
        let (service, plugin) = service(directory.path(), &hoster, Vec::new()).await;
        service.set_check_pauses(&[Duration::ZERO; 2]);

        let mut results = without_account(&service, &plugin, 3).await;
        results.extend(with_account(&service, 3).await);

        assert_eq!(count(&results, LinkStatus::Unknown), 6, "{status}");
        assert_eq!(hoster.requests().len(), 6, "{status}");
        assert_eq!(plugin.calls.load(Ordering::SeqCst), 2, "{status}");
    }
}

/// Too many requests after a silent try: that is the end, whatever is still open.
#[tokio::test]
async fn a_429_ends_the_tries_too() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (hoster, service, plugin) = installed(directory.path(), |number| {
        Some(if number == 1 { SILENT } else { 429 })
    })
    .await;

    let results = without_account(&service, &plugin, 4).await;

    assert_eq!(count(&results, LinkStatus::Unknown), 4, "{results:?}");
    assert_eq!(hoster.requests().len(), 2);
}

/// The plugin turns a request without an answer into "unknown"; the check knows it all the same,
/// and asks for the open links alone.
#[tokio::test]
async fn an_accounts_check_asks_again_for_the_links_without_an_answer() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (hoster, service, _plugin) = installed(directory.path(), |number| {
        Some(match number {
            2 | 4 => SILENT,
            1 => 404,
            _ => 200,
        })
    })
    .await;

    let results = with_account(&service, 3).await;

    assert_eq!(count(&results, LinkStatus::Offline), 1, "{results:?}");
    assert_eq!(count(&results, LinkStatus::Online), 2, "{results:?}");
    assert_eq!(results.len(), 3, "one answer a link: {results:?}");
    assert_eq!(hoster.requests().len(), 5);
}

/// The tries of an account's check end at the first silence each, however many links are open.
#[tokio::test]
async fn an_account_whose_hoster_stays_silent_costs_two_more_requests() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (hoster, service, _plugin) = installed(directory.path(), |_| Some(SILENT)).await;

    let results = with_account(&service, 3).await;

    assert_eq!(count(&results, LinkStatus::Unknown), 3, "{results:?}");
    assert_eq!(hoster.requests().len(), 3 + 2);
}
