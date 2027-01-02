//! The link check (RD-1790-02): `POST /link/infos` with several links a request. The answers are
//! written after the service's documentation; no account was used.

use std::sync::Arc;

use rd_plugin_api::test_support::{ScriptedHost as MockHost, json_response};
use rd_plugin_api::{CheckRequest, ClientIdentity, HostHttpResponse, Resolver, ResolverHost};
use rd_plugin_types::{AccountId, FailureKind, LinkStatus, PluginLinkCheck};

use super::AllDebridResolver;
use crate::link_check::{LINKS_PER_REQUEST, MAX_REQUESTS};

const INFOS: &str = "https://api.alldebrid.com/v4/link/infos";

fn answer(body: &str) -> HostHttpResponse {
    json_response(200, INFOS, body)
}

fn links(count: usize) -> Vec<String> {
    (0..count)
        .map(|number| format!("https://example.test/f/{number}"))
        .collect()
}

/// A request's answer that knows every one of `links`.
fn all_there(links: &[String]) -> HostHttpResponse {
    let infos: Vec<_> = links
        .iter()
        .map(|link| serde_json::json!({"link": link, "filename": "a.rar", "size": 7}))
        .collect();
    answer(&serde_json::json!({"status": "success", "data": {"infos": infos}}).to_string())
}

async fn check(
    host: &Arc<MockHost>,
    urls: &[String],
) -> Result<Vec<PluginLinkCheck>, rd_plugin_types::Failure> {
    AllDebridResolver::new(Arc::clone(host) as Arc<dyn ResolverHost>)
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

/// Each link is found by its own entry, whatever the order, and only `LINK_DOWN` says that a file
/// is gone.
#[tokio::test]
async fn one_request_answers_for_every_link_by_itself() {
    let host = MockHost::new(
        answer(
            r#"{"status":"success","data":{"infos":[
                {"link":"https://example.test/f/1","error":{"code":"LINK_DOWN","message":"gone"}},
                {"link":"https://example.test/f/0","filename":"release.rar","size":4096,"host":"example","hostDomain":"example.test"},
                {"link":"https://example.test/f/2","error":{"code":"LINK_HOST_NOT_SUPPORTED","message":"no"}},
                {"link":"https://example.test/f/3","error":{"code":"LINK_PASS_PROTECTED","message":"no"}},
                {"link":"https://example.test/f/4","error":{"code":"LINK_TEMPORARY_UNAVAILABLE","message":"no"}},
                {"link":"https://example.test/f/5","filename":"text.rar","size":"12"},
                {"link":"https://example.test/f/6","filename":"","size":0}
            ]}}"#,
        ),
        true,
    );
    let checks = check(&host, &links(8)).await.expect("checked");

    assert_eq!(
        states(&checks),
        [
            LinkStatus::Online,
            LinkStatus::Offline,
            LinkStatus::Unknown,
            LinkStatus::Unknown,
            LinkStatus::Unknown,
            LinkStatus::Online,
            LinkStatus::Unknown,
            LinkStatus::Unknown,
        ]
    );
    assert_eq!(checks[0].file_name.as_deref(), Some("release.rar"));
    assert_eq!(checks[0].size.map(|size| size.get()), Some(4096));
    assert_eq!(checks[5].size.map(|size| size.get()), Some(12));

    let request = host.request(0);
    assert_eq!(host.request_count(), 1);
    assert_eq!(request.method, "POST");
    assert_eq!(request.url.as_str(), INFOS);
    let body = String::from_utf8(request.body.clone()).expect("text");
    assert!(
        body.starts_with("link%5B%5D=https%3A%2F%2Fexample.test%2Ff%2F0&link%5B%5D="),
        "{body}"
    );
    assert!(request.headers.iter().any(|header| {
        header.name == "Authorization"
            && header.value_template == "Bearer {{secret:alldebrid_api_key}}"
    }));
}

#[tokio::test]
async fn a_long_list_goes_out_in_a_few_requests_with_a_pause() {
    let all = links(LINKS_PER_REQUEST * (MAX_REQUESTS + 1));
    let host =
        MockHost::with_responses(all.chunks(LINKS_PER_REQUEST).map(all_there).collect(), true);
    let checks = check(&host, &all).await.expect("checked");

    assert_eq!(host.request_count(), MAX_REQUESTS);
    assert_eq!(checks.len(), all.len());
    let known = LINKS_PER_REQUEST * MAX_REQUESTS;
    assert!(
        checks[..known]
            .iter()
            .all(|check| check.status == LinkStatus::Online)
    );
    assert!(
        checks[known..]
            .iter()
            .all(|check| check.status == LinkStatus::Unknown)
    );
    let waits = host.waits.lock().expect("mock lock").clone();
    assert_eq!(waits, vec![1; MAX_REQUESTS - 1]);
}

/// What was answered before stays; the rest is open, and nobody hears of a wait.
#[tokio::test]
async fn the_first_refusal_ends_the_questions_and_holds_nothing() {
    let all = links(LINKS_PER_REQUEST * 3);
    let maintenance = r#"{"status":"error","error":{"code":"MAINTENANCE","message":"back soon"}}"#;
    for refusal in [
        json_response(429, INFOS, "slow down"),
        json_response(503, INFOS, ""),
        answer(maintenance),
        answer("<html>"),
    ] {
        let host =
            MockHost::with_responses(vec![all_there(&all[..LINKS_PER_REQUEST]), refusal], true);
        let checks = check(&host, &all).await.expect("a refusal is no failure");
        assert_eq!(host.request_count(), 2);
        assert_eq!(
            checks
                .iter()
                .filter(|check| check.status == LinkStatus::Online)
                .count(),
            LINKS_PER_REQUEST
        );
        assert!(
            checks[LINKS_PER_REQUEST..]
                .iter()
                .all(|check| check.status == LinkStatus::Unknown)
        );
    }
}

/// A key that is missing or not taken is named, not hidden behind open links.
#[tokio::test]
async fn a_key_that_does_not_work_is_named() {
    let host = MockHost::with_responses(Vec::new(), false);
    let failure = check(&host, &links(1)).await.expect_err("no key");
    assert_eq!(failure.code.as_deref(), Some("alldebrid.api_key_missing"));

    let host = MockHost::new(
        answer(r#"{"status":"error","error":{"code":"AUTH_BAD_APIKEY","message":"no"}}"#),
        true,
    );
    let failure = check(&host, &links(1)).await.expect_err("bad key");
    assert_eq!(failure.category, FailureKind::AccountInvalid);
}
