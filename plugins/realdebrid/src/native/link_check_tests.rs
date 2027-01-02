//! The link check (RD-1790-02): `POST /unrestrict/check` for a few covered links, and nothing that
//! could hold a download. The answers are written after the service's documentation, the one for a
//! missing file after the one answer measured.

use std::sync::Arc;

use rd_plugin_api::test_support::{ScriptedHost as MockHost, json_response};
use rd_plugin_api::{CheckRequest, ClientIdentity, HostHttpResponse, Resolver, ResolverHost};
use rd_plugin_types::{AccountId, FailureKind, LinkStatus, PluginLinkCheck};

use super::RealDebridResolver;
use crate::link_check::MAX_LINKS;

const BASE: &str = "https://api.real-debrid.com/rest/1.0";

fn catalogue() -> HostHttpResponse {
    json_response(
        200,
        &format!("{BASE}/hosts/domains"),
        r#"["1fichier.com","rapidgator.net"]"#,
    )
}

fn about_link(status: u16, body: &str) -> HostHttpResponse {
    json_response(status, &format!("{BASE}/unrestrict/check"), body)
}

fn there() -> HostHttpResponse {
    about_link(
        200,
        r#"{"host":"1fichier.com","link":"x","filename":"release.rar","filesize":4096,"supported":1}"#,
    )
}

fn gone() -> HostHttpResponse {
    about_link(404, r#"{"error":"unavailable_file","error_code":24}"#)
}

fn links(count: usize) -> Vec<String> {
    (0..count)
        .map(|number| format!("https://1fichier.com/?link{number}"))
        .collect()
}

async fn check(
    host: &Arc<MockHost>,
    urls: &[String],
) -> Result<Vec<PluginLinkCheck>, rd_plugin_types::Failure> {
    RealDebridResolver::new(Arc::clone(host) as Arc<dyn ResolverHost>)
        .check(CheckRequest {
            urls: urls.iter().map(|url| url.parse().expect("URL")).collect(),
            client: ClientIdentity {
                account_id: Some(AccountId::new()),
                proxy_profile_id: None,
                tls_revision: 0,
            },
        })
        .await
}

fn states(checks: &[PluginLinkCheck]) -> Vec<LinkStatus> {
    checks.iter().map(|check| check.status).collect()
}

#[tokio::test]
async fn a_file_that_is_there_and_one_that_is_gone_are_told_apart() {
    let host = MockHost::with_responses(vec![catalogue(), there(), gone()], true);
    let checks = check(&host, &links(2)).await.expect("checked");

    assert_eq!(states(&checks), [LinkStatus::Online, LinkStatus::Offline]);
    assert_eq!(checks[0].file_name.as_deref(), Some("release.rar"));
    assert_eq!(checks[0].size.map(|size| size.get()), Some(4096));

    let requests = host.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[1].method, "POST");
    assert_eq!(
        requests[1].url.as_str(),
        format!("{BASE}/unrestrict/check").as_str()
    );
    assert_eq!(
        requests[1].body,
        b"link=https%3A%2F%2F1fichier.com%2F%3Flink0"
    );
    for request in &requests {
        assert!(
            request
                .headers
                .iter()
                .all(|header| header.name != "Authorization"),
            "no question of the check needs the token"
        );
    }
}

/// At most [`MAX_LINKS`] a run, with a pause between two; the rest stays open.
#[tokio::test]
async fn a_long_list_is_asked_about_slowly_and_only_in_part() {
    let mut answers = vec![catalogue()];
    answers.extend((0..MAX_LINKS + 5).map(|_| there()));
    let host = MockHost::with_responses(answers, true);
    let checks = check(&host, &links(MAX_LINKS + 5)).await.expect("checked");

    assert_eq!(host.request_count(), 1 + MAX_LINKS);
    assert_eq!(checks.len(), MAX_LINKS + 5);
    for (index, check) in checks.iter().enumerate() {
        let expected = if index < MAX_LINKS {
            LinkStatus::Online
        } else {
            LinkStatus::Unknown
        };
        assert_eq!(check.status, expected, "link {index}");
    }
    let waits = host.waits.lock().expect("mock lock").clone();
    assert_eq!(waits, vec![1; MAX_LINKS - 1]);
}

/// The owner's report of 1.5.1 was a check that made every link wait. The first `429`, with a code
/// or without, ends the questions, and nobody hears of a wait.
#[tokio::test]
async fn the_first_rate_limit_ends_the_questions_and_holds_nothing() {
    for refusal in [
        r#"{"error":"too_many_requests","error_code":34}"#,
        r#"{"error":"slow_down","error_code":5}"#,
        "<html>slow down</html>",
    ] {
        let host =
            MockHost::with_responses(vec![catalogue(), gone(), about_link(429, refusal)], true);
        let checks = check(&host, &links(4))
            .await
            .expect("a check never fails on a rate limit");
        assert_eq!(
            states(&checks),
            [
                LinkStatus::Offline,
                LinkStatus::Unknown,
                LinkStatus::Unknown,
                LinkStatus::Unknown
            ],
            "{refusal}"
        );
        assert_eq!(host.request_count(), 3, "{refusal}");
    }
}

/// A server error ends them as well; a code about the one link does not, and only 24 says that a
/// file is gone.
#[tokio::test]
async fn only_an_answer_about_the_file_says_that_it_is_gone() {
    let host = MockHost::with_responses(
        vec![
            catalogue(),
            about_link(403, r#"{"error":"infringing_file","error_code":35}"#),
            about_link(503, r#"{"error":"hoster_unavailable","error_code":19}"#),
            about_link(200, r#"{"supported":0,"filename":"x.rar"}"#),
            about_link(200, "{}"),
            gone(),
            about_link(404, "not found"),
        ],
        true,
    );
    let checks = check(&host, &links(8)).await.expect("checked");
    let mut expected = vec![LinkStatus::Unknown; 8];
    expected[4] = LinkStatus::Offline;
    assert_eq!(states(&checks), expected);
    assert_eq!(host.request_count(), 7, "a 404 without a code ends the run");
}

#[tokio::test]
async fn a_catalogue_that_cannot_be_read_leaves_every_link_open() {
    let host = MockHost::with_responses(
        vec![json_response(
            429,
            &format!("{BASE}/hosts/domains"),
            r#"{"error":"too_many_requests","error_code":34}"#,
        )],
        true,
    );
    let checks = check(&host, &links(2)).await.expect("checked");
    assert_eq!(states(&checks), [LinkStatus::Unknown; 2]);
    assert_eq!(host.request_count(), 1);
}

/// A hoster the catalogue does not list is not Real-Debrid's to check.
#[tokio::test]
async fn an_uncovered_hoster_is_never_asked_about() {
    let foreign = "https://example.test/f/abc123".to_owned();
    let host = MockHost::with_responses(vec![catalogue()], true);
    let failure = check(&host, std::slice::from_ref(&foreign))
        .await
        .expect_err("unsupported");
    assert_eq!(failure.category, FailureKind::Unsupported);
    assert_eq!(failure.code.as_deref(), Some("realdebrid.host_unsupported"));

    let host = MockHost::with_responses(vec![catalogue(), there()], true);
    let mut mixed = vec![foreign];
    mixed.extend(links(1));
    let checks = check(&host, &mixed).await.expect("checked");
    assert_eq!(states(&checks), [LinkStatus::Unknown, LinkStatus::Online]);
}
