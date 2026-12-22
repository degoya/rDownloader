use std::sync::Arc;

use plugin_common::FailureKind as CommonFailureKind;
use rd_plugin_api::test_support::{
    ScriptedHost as MockHost, account_client, account_request, guest_client, guest_request,
    json_response,
};
use rd_plugin_api::{
    CheckRequest, ClientIdentity, HostHttpRequest, HostHttpResponse, Resolver, ResolverHost,
};
use rd_plugin_types::{AccountId, FailureKind, LinkStatus};

use super::PremiumToResolver;
use crate::api;

const FILE_URL: &str = "https://www.rapidgator.net/file/abc123/release.rar.html";

fn traffic_response(body: &str) -> HostHttpResponse {
    json_response(200, "https://api.premium.to/api/2/traffic.php", body)
}

fn hosts_response(body: &str) -> HostHttpResponse {
    json_response(200, "https://api.premium.to/api/2/hosts.php", body)
}

fn assert_credential_query(request: &HostHttpRequest) {
    let query: Vec<(&str, &str)> = request
        .query
        .iter()
        .map(|entry| (entry.name.as_str(), entry.value_template.as_str()))
        .collect();
    assert_eq!(
        query,
        vec![
            ("userid", "{{username}}"),
            ("apikey", "{{secret:premiumto_api_key}}"),
        ]
    );
    assert!(request.headers.is_empty());
    assert_eq!(request.method, "GET");
}

#[tokio::test]
async fn happy_path_resolve_returns_the_getfile_endpoint_without_credentials() {
    let host = MockHost::with_responses(
        vec![
            hosts_response(
                r#"{"code":200,"hosts":["Rapidgator.net","ddownload.com","rapidgator.net"]}"#,
            ),
            traffic_response(r#"{"code":200,"traffic":1000,"specialtraffic":234}"#),
        ],
        true,
    );
    let resolver = PremiumToResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);
    let resolved = resolver
        .resolve(account_request(FILE_URL))
        .await
        .expect("resolved");

    assert_eq!(
        resolved.url.as_str(),
        "https://api.premium.to/api/2/getfile.php?link=https%3A%2F%2Fwww.rapidgator.net%2Ffile%2Fabc123%2Frelease.rar.html"
    );
    assert_eq!(resolved.file_name, None);
    assert_eq!(resolved.size, None);
    assert!(resolved.headers.is_empty());
    assert_eq!(resolved.checksum, None);

    let requests = host.requests.lock().expect("mock lock");
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0].url.as_str(),
        "https://api.premium.to/api/2/hosts.php"
    );
    assert_credential_query(&requests[0]);
    assert_eq!(
        requests[1].url.as_str(),
        "https://api.premium.to/api/2/traffic.php"
    );
    assert_credential_query(&requests[1]);
}

#[tokio::test]
async fn resolve_does_not_ask_for_traffic_when_the_hoster_is_not_in_the_catalogue() {
    let host = MockHost::new(
        hosts_response(r#"{"code":200,"hosts":["rapidgator.net","ddownload.com"]}"#),
        true,
    );
    let resolver = PremiumToResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);
    let failure = resolver
        .resolve(account_request("https://filer.net/f/abc"))
        .await
        .expect_err("unsupported hoster");
    assert_eq!(failure.category, FailureKind::Unsupported);
    assert_eq!(failure.code.as_deref(), Some("premiumto.host_unsupported"));
    assert_eq!(host.requests.lock().expect("mock lock").len(), 1);
}

#[tokio::test]
async fn resolve_reports_spent_traffic_as_an_account_wide_rate_limit() {
    let host = MockHost::with_responses(
        vec![
            hosts_response(r#"{"code":200,"hosts":["rapidgator.net"]}"#),
            traffic_response(r#"{"code":200,"traffic":0,"specialtraffic":0}"#),
        ],
        true,
    );
    let resolver = PremiumToResolver::new(host as Arc<dyn ResolverHost>);
    let failure = resolver
        .resolve(account_request(FILE_URL))
        .await
        .expect_err("no traffic");
    assert_eq!(
        failure.category,
        FailureKind::RateLimited {
            retry_after_seconds: Some(3600)
        }
    );
    assert_eq!(failure.code.as_deref(), Some("premiumto.traffic_exhausted"));
}

#[tokio::test]
async fn resolve_without_api_key_reports_api_key_missing_and_sends_nothing() {
    let host = MockHost::with_responses(Vec::new(), false);
    let resolver = PremiumToResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);
    let failure = resolver
        .resolve(account_request(FILE_URL))
        .await
        .expect_err("missing key");
    assert_eq!(failure.category, FailureKind::AuthRequired);
    assert_eq!(failure.code.as_deref(), Some("premiumto.api_key_missing"));
    assert!(host.requests.lock().expect("mock lock").is_empty());
}

#[tokio::test]
async fn resolve_without_an_account_reports_account_missing() {
    let host = MockHost::with_responses(Vec::new(), true);
    let resolver = PremiumToResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);
    let failure = resolver
        .resolve(guest_request(FILE_URL))
        .await
        .expect_err("no account");
    assert_eq!(failure.category, FailureKind::AuthRequired);
    assert_eq!(failure.code.as_deref(), Some("premiumto.account_missing"));
    assert!(host.requests.lock().expect("mock lock").is_empty());
}

#[tokio::test]
async fn check_account_reports_premium_and_total_traffic() {
    let host = MockHost::new(
        traffic_response(r#"{"code":200,"traffic":1234,"specialtraffic":4321}"#),
        true,
    );
    let resolver = PremiumToResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);
    let status = resolver
        .check_account(AccountId::new())
        .await
        .expect("status");
    assert!(status.valid);
    assert!(status.premium);
    assert_eq!(status.traffic_left.map(|bytes| bytes.get()), Some(5555));
    assert_eq!(status.traffic_used, None);
    assert_eq!(plugin_common::native::label_summary(&status.label), "");

    let requests = host.requests.lock().expect("mock lock");
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].url.as_str(),
        "https://api.premium.to/api/2/traffic.php"
    );
    assert_credential_query(&requests[0]);
}

#[tokio::test]
async fn check_account_without_api_key_sends_nothing() {
    let host = MockHost::with_responses(Vec::new(), false);
    let resolver = PremiumToResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);
    let failure = resolver
        .check_account(AccountId::new())
        .await
        .expect_err("missing key");
    assert_eq!(failure.category, FailureKind::AuthRequired);
    assert_eq!(failure.code.as_deref(), Some("premiumto.api_key_missing"));
    assert!(host.requests.lock().expect("mock lock").is_empty());
}

#[tokio::test]
async fn check_account_with_bad_credentials_reports_account_invalid() {
    let host = MockHost::new(
        traffic_response(r#"{"code":401,"message":"Invalid API authentication"}"#),
        true,
    );
    let resolver = PremiumToResolver::new(host as Arc<dyn ResolverHost>);
    let failure = resolver
        .check_account(AccountId::new())
        .await
        .expect_err("bad credentials");
    assert_eq!(failure.category, FailureKind::AccountInvalid);
    assert_eq!(failure.code.as_deref(), Some("premiumto.auth_invalid"));
}

#[tokio::test]
async fn check_account_with_a_malformed_success_is_an_invalid_response() {
    let host = MockHost::new(traffic_response(r#"{"code":200}"#), true);
    let resolver = PremiumToResolver::new(host as Arc<dyn ResolverHost>);
    let failure = resolver
        .check_account(AccountId::new())
        .await
        .expect_err("no traffic field");
    assert_eq!(
        failure.category,
        FailureKind::Transient {
            retry_after_seconds: None
        }
    );
    assert_eq!(failure.code.as_deref(), Some("premiumto.invalid_response"));
}

#[tokio::test]
async fn check_account_with_html_instead_of_json_falls_back_to_the_http_status() {
    let host = MockHost::new(
        HostHttpResponse {
            status: 503,
            final_url: "https://api.premium.to/api/2/traffic.php"
                .parse()
                .expect("url"),
            headers: Vec::new(),
            body: b"<html>maintenance</html>".to_vec(),
        },
        true,
    );
    let resolver = PremiumToResolver::new(host as Arc<dyn ResolverHost>);
    let failure = resolver
        .check_account(AccountId::new())
        .await
        .expect_err("server error");
    assert_eq!(
        failure.category,
        FailureKind::Transient {
            retry_after_seconds: Some(300)
        }
    );
    assert_eq!(failure.code.as_deref(), Some("premiumto.server_error"));
}

#[tokio::test]
async fn hosters_returns_the_enabled_catalogue_normalized() {
    let host = MockHost::new(
        hosts_response(
            r#"{"code":200,"hosts":["Rapidgator.NET"," www.ddownload.com ","1fichier.com","rapidgator.net",""]}"#,
        ),
        true,
    );
    let resolver = PremiumToResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);
    let hosters = resolver.hosters(AccountId::new()).await.expect("hosters");
    assert_eq!(
        hosters,
        vec![
            "1fichier.com".to_owned(),
            "ddownload.com".to_owned(),
            "rapidgator.net".to_owned(),
        ]
    );
    let requests = host.requests.lock().expect("mock lock");
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].url.as_str(),
        "https://api.premium.to/api/2/hosts.php"
    );
    assert_credential_query(&requests[0]);
}

#[tokio::test]
async fn hosters_without_api_key_reports_api_key_missing() {
    let host = MockHost::with_responses(Vec::new(), false);
    let resolver = PremiumToResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);
    let failure = resolver
        .hosters(AccountId::new())
        .await
        .expect_err("missing key");
    assert_eq!(failure.category, FailureKind::AuthRequired);
    assert_eq!(failure.code.as_deref(), Some("premiumto.api_key_missing"));
    assert!(host.requests.lock().expect("mock lock").is_empty());
}

fn check_request(urls: &[&str], client: ClientIdentity) -> CheckRequest {
    CheckRequest {
        urls: urls.iter().map(|url| url.parse().expect("url")).collect(),
        client,
    }
}

#[tokio::test]
async fn check_leaves_covered_links_unknown_without_fetching_a_file() {
    let host = MockHost::new(
        hosts_response(r#"{"code":200,"hosts":["rapidgator.net","ddownload.com"]}"#),
        true,
    );
    let resolver = PremiumToResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);
    let results = resolver
        .check(check_request(
            &[FILE_URL, "https://ddownload.com/abc"],
            account_client(),
        ))
        .await
        .expect("checked");
    assert_eq!(results.len(), 2);
    assert!(
        results
            .iter()
            .all(|link| link.status == LinkStatus::Unknown)
    );
    assert_eq!(results[0].url.as_str(), FILE_URL);

    let requests = host.requests.lock().expect("mock lock");
    assert_eq!(requests.len(), 1, "only the catalogue, never getfile.php");
    assert_eq!(
        requests[0].url.as_str(),
        "https://api.premium.to/api/2/hosts.php"
    );
    assert_credential_query(&requests[0]);
}

#[tokio::test]
async fn check_fails_unsupported_when_no_link_is_on_a_served_hoster() {
    let host = MockHost::new(
        hosts_response(r#"{"code":200,"hosts":["rapidgator.net"]}"#),
        true,
    );
    let resolver = PremiumToResolver::new(host as Arc<dyn ResolverHost>);
    let failure = resolver
        .check(check_request(
            &["https://filer.net/f/abc"],
            account_client(),
        ))
        .await
        .expect_err("unsupported");
    assert_eq!(failure.category, FailureKind::Unsupported);
    assert_eq!(failure.code.as_deref(), Some("premiumto.host_unsupported"));
}

#[tokio::test]
async fn check_leaves_every_link_unknown_when_the_catalogue_cannot_be_fetched() {
    let host = MockHost::new(
        traffic_response(r#"{"code":401,"message":"Invalid API authentication"}"#),
        true,
    );
    let resolver = PremiumToResolver::new(host as Arc<dyn ResolverHost>);
    let results = resolver
        .check(check_request(&[FILE_URL], account_client()))
        .await
        .expect("checked");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].status, LinkStatus::Unknown);
}

#[tokio::test]
async fn check_without_an_account_leaves_links_unknown_and_sends_nothing() {
    let host = MockHost::with_responses(Vec::new(), true);
    let resolver = PremiumToResolver::new(Arc::clone(&host) as Arc<dyn ResolverHost>);
    let results = resolver
        .check(check_request(&[FILE_URL], guest_client()))
        .await
        .expect("checked");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].status, LinkStatus::Unknown);
    assert!(host.requests.lock().expect("mock lock").is_empty());
}

#[test]
fn every_documented_api_code_maps_to_its_failure() {
    let cases = [
        (
            401,
            CommonFailureKind::AccountInvalid,
            "premiumto.auth_invalid",
        ),
        (
            400,
            CommonFailureKind::Permanent,
            "premiumto.invalid_parameters",
        ),
        (
            402,
            CommonFailureKind::Unsupported,
            "premiumto.host_unsupported",
        ),
        (
            403,
            CommonFailureKind::RateLimited(Some(3600)),
            "premiumto.traffic_exhausted",
        ),
        (404, CommonFailureKind::Offline, "premiumto.file_offline"),
        (
            429,
            CommonFailureKind::RateLimited(Some(60)),
            "premiumto.too_many_connections",
        ),
        (
            500,
            CommonFailureKind::Transient(Some(300)),
            "premiumto.host_unavailable",
        ),
    ];
    for (code, category, expected) in cases {
        let failure = api::classify(code, Some("provider text"), true);
        assert_eq!(failure.kind, category, "{code}");
        assert_eq!(failure.code, expected, "{code}");
    }
    let unknown = api::classify(418, Some("teapot"), true);
    assert_eq!(unknown.code, "premiumto.api_error");
    assert_eq!(unknown.param("api_code"), Some("418"));
    assert_eq!(unknown.param("message"), Some("teapot"));
    assert_eq!(
        api::classify(418, Some("teapot"), false).kind,
        CommonFailureKind::RateLimited(Some(600))
    );
}

#[test]
fn hosts_are_matched_exactly_or_as_a_parent_domain() {
    let hosters = api::normalize_hosters(
        ["rapidgator.net", "ddownload.com", "www.Download.com"]
            .into_iter()
            .map(str::to_owned),
    );
    assert_eq!(
        hosters,
        vec![
            "ddownload.com".to_owned(),
            "download.com".to_owned(),
            "rapidgator.net".to_owned(),
        ]
    );
    for covered in [
        "rapidgator.net",
        "www.rapidgator.net",
        "s12.rapidgator.net",
        "RAPIDGATOR.NET.",
        "www.download.com",
    ] {
        assert!(api::covers(&hosters, covered), "{covered}");
    }
    for foreign in [
        "notrapidgator.net",
        "rapidgator.net.evil.test",
        "filer.net",
        "ddownload.com.evil.test",
    ] {
        assert!(!api::covers(&hosters, foreign), "{foreign}");
    }
    // The download address only works for plain http(s) links without embedded credentials.
    assert_eq!(
        api::link_host("https://www.Rapidgator.net:443/file/abc").as_deref(),
        Some("www.rapidgator.net")
    );
    for refused in [
        "ftp://rapidgator.net/file/abc",
        "https://user:pass@rapidgator.net/file/abc",
        "not a link",
    ] {
        assert_eq!(api::link_host(refused), None, "{refused}");
    }
}
