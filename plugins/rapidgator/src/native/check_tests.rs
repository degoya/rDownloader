//! The link check without an account (RD-1640-02): one request for the public file page a link,
//! nothing of any account in it, and only an answer that is about the file counts.
//!
//! The three countdown markers are the ones measured for the free flow (`page.rs`). The page's
//! title and its size line are assumed; the pages here are written by hand.

use rd_plugin_api::test_support::{ScriptedHost as MockHost, file_response, html_response};
use rd_plugin_api::{CheckRequest, HostHttpResponse, Resolver};
use rd_plugin_types::{ByteCount, LinkStatus, PluginLinkCheck};

use super::RapidgatorResolver;

const PAGE_URL: &str = "https://rapidgator.net/file/123456";
const MARKERS: &str = "<script>var startTimerUrl = '/download/AjaxStartTimer'; \
                       var fid = 7654321; var secs = 30;</script>";

fn page(head: &str, body: &str) -> HostHttpResponse {
    html_response(
        PAGE_URL,
        &format!("<html><head>{head}</head><body>{body}{MARKERS}</body></html>"),
    )
}

fn refused(status: u16) -> HostHttpResponse {
    HostHttpResponse {
        status,
        ..html_response(PAGE_URL, "<html><title>Rapidgator</title></html>")
    }
}

/// Checks `count` links against `answers`; the mock fails a request it has no answer for.
async fn check(
    answers: Vec<HostHttpResponse>,
    count: usize,
) -> (Vec<PluginLinkCheck>, std::sync::Arc<MockHost>) {
    let host = MockHost::free(answers, None);
    let resolver = RapidgatorResolver::new(host.clone());
    let results = resolver
        .check(CheckRequest {
            urls: (0..count)
                .map(|number| {
                    format!(
                        "https://rapidgator.net/file/{}/part.rar.html",
                        123_456 + number
                    )
                    .parse()
                    .expect("url")
                })
                .collect(),
            client: rd_plugin_api::test_support::guest_client(),
        })
        .await
        .expect("a check without an account answers");
    (results, host)
}

#[tokio::test]
async fn a_file_page_is_online_and_asked_for_without_anything_of_an_account() {
    let (results, host) = check(
        vec![page(
            "<title>Download file Some.Release.part1.rar</title>",
            "<div>File size: <strong>1.53 GB</strong></div>",
        )],
        1,
    )
    .await;

    assert_eq!(results[0].status, LinkStatus::Online);
    assert_eq!(
        results[0].file_name.as_deref(),
        Some("Some.Release.part1.rar")
    );
    assert_eq!(
        results[0].size.map(ByteCount::get),
        Some(1_642_824_991),
        "1.53 GB, 1024-based"
    );
    let requests = host.requests();
    assert_eq!(requests.len(), 1, "one request a link, no login");
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].url.as_str(), PAGE_URL);
    assert!(requests[0].query.is_empty() && requests[0].body.is_empty());
    assert!(
        requests[0]
            .headers
            .iter()
            .all(|header| !header.value_template.contains("{{"))
    );
}

/// The measured markers alone say the file is there; a name or a size that is not plainly one
/// is left out rather than guessed.
#[tokio::test]
async fn a_file_page_without_a_clear_name_or_size_is_online_without_them() {
    for (head, body) in [
        ("", ""),
        (
            "<title>Rapidgator: fast file sharing</title>",
            "File size: big",
        ),
        (
            "<title>Download file </title>",
            "File size: <strong>1 GB</strong> File size: <strong>2 GB</strong>",
        ),
        ("", "File size: <strong>1.5 parsecs</strong>"),
        ("", "File size: <strong>-1 GB</strong>"),
    ] {
        let (results, _) = check(vec![page(head, body)], 1).await;
        assert_eq!(results[0].status, LinkStatus::Online, "{head}{body}");
        assert_eq!(results[0].file_name, None, "{head}{body}");
        assert_eq!(results[0].size, None, "{head}{body}");
    }
}

/// The download fails when the server offers more than one per cent less or more than the size
/// the check announced, so a size printed too roughly for that is left out: "1.5 GB" may be
/// 1.55. What is announced stays within half of it.
#[tokio::test]
async fn a_size_is_told_only_where_its_rounding_cannot_fail_the_download() {
    for (printed, told) in [
        ("1.5 GB", None),
        ("9.9 GB", None),
        ("99 MB", None),
        ("1 TB", None),
        ("0 GB", None),
        ("10.0 GB", Some(10_737_418_240)),
        ("1.50 GB", Some(1_610_612_736)),
        ("100 MB", Some(104_857_600)),
        ("700.4 MB", Some(734_422_630)),
        ("7 B", Some(7)),
    ] {
        let body = format!("File size: <strong>{printed}</strong>");
        let (results, _) = check(vec![page("", &body)], 1).await;
        assert_eq!(results[0].status, LinkStatus::Online, "{printed}");
        assert_eq!(results[0].size.map(ByteCount::get), told, "{printed}");
    }
}

/// The site's own address of the page names the file as well.
#[tokio::test]
async fn the_address_the_site_redirects_to_names_the_file() {
    for (address, name) in [
        (
            "https://rapidgator.net/file/123456/Some.rar.html",
            Some("Some.rar"),
        ),
        (
            "https://rapidgator.net/file/123456/Some%20File.rar.html",
            None,
        ),
    ] {
        let answer = html_response(address, MARKERS);
        let (results, _) = check(vec![answer], 1).await;
        assert_eq!(results[0].status, LinkStatus::Online, "{address}");
        assert_eq!(results[0].file_name.as_deref(), name, "{address}");
    }
}

/// Measured on 2026-12-23: an invented link does not answer 404 but leads to the page that sells
/// an account. A file that exists may be answered the same way, so this says nothing about it.
#[tokio::test]
async fn a_redirect_to_the_premium_page_is_unknown() {
    const PREMIUM: &str = "https://rapidgator.net/article/premium";
    const TITLE: &str = "<html><title>Rapidgator: Buy premium account</title></html>";
    // The page as it was measured, and one that carried the countdown markers all the same.
    for body in [TITLE.to_owned(), format!("{TITLE}{MARKERS}")] {
        let (results, _) = check(vec![html_response(PREMIUM, &body)], 1).await;
        assert_eq!(results[0].status, LinkStatus::Unknown, "{body}");
        assert_eq!(results[0].file_name, None);
    }
    // The redirect itself, where it was not followed.
    let (results, _) = check(vec![refused(302)], 1).await;
    assert_eq!(results[0].status, LinkStatus::Unknown);
}

/// The page of another file is no answer about this one.
#[tokio::test]
async fn the_page_of_another_file_is_unknown() {
    let other = html_response("https://rapidgator.net/file/99/Other.rar.html", MARKERS);
    let (results, _) = check(vec![other], 1).await;
    assert_eq!(results[0].status, LinkStatus::Unknown);
}

#[tokio::test]
async fn only_a_page_that_does_not_exist_is_offline() {
    for status in [404, 410] {
        let (results, _) = check(vec![refused(status)], 1).await;
        assert_eq!(results[0].status, LinkStatus::Offline, "{status}");
    }
    for status in [401, 403, 500, 503] {
        let (results, _) = check(vec![refused(status)], 1).await;
        assert_eq!(results[0].status, LinkStatus::Unknown, "{status}");
    }
}

#[tokio::test]
async fn a_page_that_says_nothing_about_the_file_is_unknown() {
    for body in [
        "<html><title>Just a moment...</title><div id=\"challenge\"></div></html>".to_owned(),
        "<html><title>Rapidgator</title><p>File not found</p></html>".to_owned(),
        "<html>This file can be downloaded by premium only</html>".to_owned(),
        format!("<html>You have reached your daily limit of downloads{MARKERS}</html>"),
    ] {
        let (results, _) = check(vec![html_response(PAGE_URL, &body)], 1).await;
        assert_eq!(results[0].status, LinkStatus::Unknown, "{body}");
    }
}

/// A hotlinked file is served at the page's address.
#[tokio::test]
async fn a_file_served_at_the_page_address_is_online() {
    let (results, _) = check(vec![file_response(PAGE_URL)], 1).await;
    assert_eq!(results[0].status, LinkStatus::Online);
}

#[tokio::test]
async fn one_link_that_fails_does_not_cost_the_others_and_a_429_ends_the_check() {
    // Each answer comes from the page of the link it is for: another file's page says nothing.
    let online = |number: u32| {
        let address = format!("https://rapidgator.net/file/{}", 123_456 + number);
        html_response(&address, &format!("<html><body>{MARKERS}</body></html>"))
    };
    let answers = vec![refused(503), online(1), refused(429), online(3)];
    let (results, host) = check(answers, 4).await;

    let statuses: Vec<LinkStatus> = results.iter().map(|result| result.status).collect();
    assert_eq!(
        statuses,
        [
            LinkStatus::Unknown,
            LinkStatus::Online,
            LinkStatus::Unknown,
            LinkStatus::Unknown
        ]
    );
    assert_eq!(host.request_count(), 3, "nothing is asked after the 429");
}
