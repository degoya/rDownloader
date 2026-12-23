use std::sync::Arc;

use rd_plugin_api::test_support::{
    ScriptedHost as MockHost, account_client, account_request, guest_request, json_response,
    query_value,
};
use rd_plugin_api::{HostHttpResponse, Resolver, ResolverHost};
use rd_plugin_types::{AccountId, FailureKind};

use super::PremiumToResolver;

const LINK: &str = "https://uploaded.net/file/abc?a=1&b=2";

fn answer(method: &str, body: &str) -> HostHttpResponse {
    json_response(200, &format!("https://api.premium.to/api/2/{method}"), body)
}

fn resolver(host: &Arc<MockHost>) -> PremiumToResolver {
    PremiumToResolver::new(Arc::clone(host) as Arc<dyn ResolverHost>)
}

/// One request, over TLS to the API host, with both credentials as markers and nothing else.
fn assert_one_call(host: &MockHost, method: &str) {
    assert_eq!(host.request_count(), 1);
    let request = host.request(0);
    assert_eq!(request.method, "GET");
    assert_eq!(
        request.url.as_str(),
        format!("https://api.premium.to/api/2/{method}")
    );
    assert_eq!(request.query.len(), 2);
    assert_eq!(query_value(&request, "userid"), Some("{{username}}"));
    assert_eq!(
        query_value(&request, "apikey"),
        Some("{{secret:premiumto_api_key}}")
    );
    assert!(request.headers.is_empty());
    assert!(request.body.is_empty());
}

#[tokio::test]
async fn check_account_reports_the_traffic_left() {
    let host = MockHost::new(
        answer(
            "traffic.php",
            r#"{"code":200,"traffic":1234,"specialtraffic":1234}"#,
        ),
        true,
    );
    let status = resolver(&host)
        .check_account(AccountId::new())
        .await
        .expect("status");
    assert!(status.valid);
    assert!(status.premium);
    assert_eq!(status.traffic_left.map(|bytes| bytes.get()), Some(2468));
    assert_one_call(&host, "traffic.php");
}

#[tokio::test]
async fn check_account_without_traffic_is_valid_and_not_premium() {
    let host = MockHost::new(
        answer(
            "traffic.php",
            r#"{"code":200,"traffic":0,"specialtraffic":0}"#,
        ),
        true,
    );
    let status = resolver(&host)
        .check_account(AccountId::new())
        .await
        .expect("status");
    assert!(status.valid);
    assert!(!status.premium);
    assert_eq!(status.traffic_left.map(|bytes| bytes.get()), Some(0));
}

#[tokio::test]
async fn a_wrong_key_is_named_although_the_status_is_200() {
    let body = r#"{"code":401,"message":"Invalid API authentication"}"#;
    let host = MockHost::new(answer("traffic.php", body), true);
    let failure = resolver(&host)
        .check_account(AccountId::new())
        .await
        .expect_err("a wrong key");
    assert_eq!(failure.category, FailureKind::AccountInvalid);
    assert_eq!(failure.code.as_deref(), Some("premiumto.bad_credentials"));

    let host = MockHost::new(answer("hosts.php", body), true);
    let failure = resolver(&host)
        .hosters(AccountId::new())
        .await
        .expect_err("a wrong key");
    assert_eq!(failure.code.as_deref(), Some("premiumto.bad_credentials"));
}

#[tokio::test]
async fn hosters_come_from_the_accounts_list() {
    let host = MockHost::new(
        answer(
            "hosts.php",
            r#"{"code":200,"hosts":["uploaded.net","1fichier.com"]}"#,
        ),
        true,
    );
    let hosters = resolver(&host)
        .hosters(AccountId::new())
        .await
        .expect("hosters");
    assert_eq!(hosters, ["1fichier.com", "uploaded.net"]);
    assert_one_call(&host, "hosts.php");
}

/// The method that takes a link delivers the file, so resolving asks nothing; what it returns
/// holds neither a credential nor a marker for one.
#[tokio::test]
async fn resolve_writes_the_address_and_makes_no_request() {
    let host = MockHost::with_responses(Vec::new(), true);
    let resolved = resolver(&host)
        .resolve(account_request(LINK))
        .await
        .expect("resolved");
    let address = resolved.url.as_str();
    assert_eq!(
        address,
        "https://api.premium.to/api/2/getfile.php?link=https%3A%2F%2Fuploaded.net%2Ffile%2Fabc%3Fa%3D1%26b%3D2"
    );
    for part in ["userid", "apikey", "{{", "%7B"] {
        assert!(!address.contains(part), "{part} in {address}");
    }
    assert_eq!(resolved.file_name, None);
    assert_eq!(resolved.size, None);
    assert_eq!(resolved.checksum, None);
    assert_eq!(host.request_count(), 0);
}

#[tokio::test]
async fn without_a_key_nothing_is_asked() {
    let host = MockHost::with_responses(Vec::new(), false);
    let plugin = resolver(&host);
    let failures = [
        plugin
            .resolve(account_request(LINK))
            .await
            .expect_err("no key"),
        plugin
            .check_account(AccountId::new())
            .await
            .expect_err("no key"),
        plugin.hosters(AccountId::new()).await.expect_err("no key"),
    ];
    for failure in failures {
        assert_eq!(failure.category, FailureKind::AuthRequired);
        assert_eq!(failure.code.as_deref(), Some("premiumto.api_key_missing"));
    }
    assert_eq!(host.request_count(), 0);
}

#[tokio::test]
async fn resolve_without_an_account_is_refused() {
    let host = MockHost::with_responses(Vec::new(), true);
    let failure = resolver(&host)
        .resolve(guest_request(LINK))
        .await
        .expect_err("no account");
    assert_eq!(failure.category, FailureKind::AuthRequired);
    assert_eq!(failure.code.as_deref(), Some("premiumto.account_missing"));
}

#[tokio::test]
async fn a_link_cannot_be_checked() {
    let host = MockHost::with_responses(Vec::new(), true);
    let failure = resolver(&host)
        .check(rd_plugin_api::CheckRequest {
            urls: vec![LINK.parse().expect("URL")],
            client: account_client(),
        })
        .await
        .expect_err("unsupported");
    assert_eq!(failure.category, FailureKind::Unsupported);
    assert_eq!(
        failure.code.as_deref(),
        Some(crate::messages::CHECK_UNSUPPORTED.0)
    );
    assert_eq!(host.request_count(), 0);
}

#[test]
fn any_web_link_is_a_candidate_and_a_disguised_one_is_not() {
    assert!(crate::resolver::matches(LINK));
    assert!(crate::resolver::matches("HTTP://Example.TEST/f/abc"));
    for link in [
        "https://x@example.test/f/abc",
        "https://example.test\\f/abc",
        "ftp://example.test/f/abc",
        "magnet:?xt=urn:btih:da39a3ee5e6b4b0d3255bfef95601890afd80709",
    ] {
        assert!(!crate::resolver::matches(link), "{link}");
    }
}
