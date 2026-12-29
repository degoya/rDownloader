//! Which hosts a transfer may carry the account's credential to (RD-120-38). The redirect case
//! is a question about the address the bytes finally come from, which is why every assertion
//! below is about a target rather than about a source.

use rd_provider_registry::{
    CredentialKind, ProviderKind, ProviderSource, ProviderSpec, SecretFilledBy, SecretSlot,
    TransferAuth,
};
use url::Url;

use super::{basic_allowed, download_authorization, download_query, transfers_by_query};

fn url(value: &str) -> Url {
    Url::parse(value).expect("url")
}

/// A Seedr-shaped row, built by hand so no process-wide table takes part.
fn basic_provider(username_required: bool, domains: &[&str]) -> ProviderSpec {
    ProviderSpec {
        slug: "seedr".to_owned(),
        display_name: "Seedr".to_owned(),
        kind: ProviderKind::Hoster,
        credentials: if username_required {
            CredentialKind::UsernamePassword
        } else {
            CredentialKind::ApiKey
        },
        username_required,
        transfer_auth: TransferAuth::Basic,
        secrets: vec![SecretSlot {
            reference: "seedr_password".to_owned(),
            domains: domains.iter().map(|domain| (*domain).to_owned()).collect(),
            mode: None,
            filled_by: SecretFilledBy::Person,
            requests_per_second: None,
        }],
        request_domains: vec!["www.seedr.cc".to_owned()],
        session_token: None,
        cookie_scope: None,
        match_hosts: vec!["www.seedr.cc".to_owned()],
        host_aliases: Vec::new(),
        source: ProviderSource::Plugin,
        plugin_id: None,
        plugin_version: None,
    }
}

#[test]
fn a_basic_credential_rides_only_to_the_hosts_its_slot_names() {
    let spec = basic_provider(true, &["www.seedr.cc"]);
    assert_eq!(
        download_authorization(
            &spec,
            &url("https://www.seedr.cc/rest/file/42"),
            Some("user"),
            "password"
        )
        .expect("a pair"),
        // base64("user:password")
        Some("Basic dXNlcjpwYXNzd29yZA==".to_owned())
    );
    // Seedr's own storage host is a sibling, not the host the credential was declared for; a
    // foreign CDN, a look-alike and a cleartext address are further off still.
    for elsewhere in [
        "https://d1.seedr.cc/ff/file.mkv",
        "https://cdn.foreign.test/file.mkv",
        "https://www.seedr.cc.evil.test/rest/file/42",
        "http://www.seedr.cc/rest/file/42",
    ] {
        assert!(!basic_allowed(&spec, &url(elsewhere)), "{elsewhere}");
        assert_eq!(
            download_authorization(&spec, &url(elsewhere), Some("user"), "password")
                .expect("no refusal"),
            None,
            "{elsewhere}"
        );
    }
}

/// A row that declares nothing keeps the arrangement every provider had before: the transfer
/// carries nothing the account holds, whatever the host.
#[test]
fn a_row_without_transfer_auth_sends_nothing() {
    let mut spec = basic_provider(true, &["www.seedr.cc"]);
    spec.transfer_auth = TransferAuth::None;
    assert_eq!(
        download_authorization(
            &spec,
            &url("https://www.seedr.cc/rest/file/42"),
            Some("user"),
            "password"
        )
        .expect("no refusal"),
        None
    );
    // Nor does a kind whose secret is not the credential, whatever the row claims.
    let mut cookies = basic_provider(true, &["www.seedr.cc"]);
    cookies.credentials = CredentialKind::ApiKeyOrCookies;
    assert!(!basic_allowed(
        &cookies,
        &url("https://www.seedr.cc/rest/file/42")
    ));
}

/// Both directions of the empty-name rule, on the transfer path: required means refused,
/// not required means `base64(":secret")` — Pixeldrain's shape.
#[test]
fn an_empty_name_is_a_refusal_unless_the_row_does_not_require_one() {
    let target = url("https://www.seedr.cc/rest/file/42");
    for username in [None, Some("")] {
        let failure = download_authorization(
            &basic_provider(true, &["www.seedr.cc"]),
            &target,
            username,
            "password",
        )
        .expect_err("half a credential");
        assert_eq!(failure.code.as_deref(), Some("plugin.username_missing"));
        assert!(!failure.message.contains("password"), "{}", failure.message);

        assert_eq!(
            download_authorization(
                &basic_provider(false, &["www.seedr.cc"]),
                &target,
                username,
                "api-key"
            )
            .expect("an empty name is allowed here"),
            Some("Basic OmFwaS1rZXk=".to_owned())
        );
    }
}

/// The OAuth path is unchanged by the second shape.
#[test]
fn an_oauth_row_still_gets_its_bearer_token() {
    let mut spec = basic_provider(false, &["www.googleapis.com"]);
    spec.credentials = CredentialKind::OAuth;
    spec.transfer_auth = TransferAuth::None;
    assert_eq!(
        download_authorization(
            &spec,
            &url("https://www.googleapis.com/drive/v3/files/a"),
            None,
            "token"
        )
        .expect("no refusal"),
        Some("Bearer token".to_owned())
    );
}

/// A row that declares `transfer_auth = "query"` (RD-1630-08).
fn query_provider(domains: &[&str]) -> ProviderSpec {
    let mut spec = basic_provider(true, domains);
    spec.credentials = CredentialKind::ApiKey;
    spec.transfer_auth = TransferAuth::Query {
        username: "userid".to_owned(),
        secret: "apikey".to_owned(),
    };
    spec
}

fn key() -> secrecy::SecretString {
    secrecy::SecretString::from("the-key".to_owned())
}

/// TLS on its own port and an exact host of the slot, and no header beside it.
#[test]
fn a_query_credential_goes_only_to_the_hosts_its_slot_names() {
    let spec = query_provider(&["www.seedr.cc"]);
    let target = url("https://www.seedr.cc/getfile.php?link=x");
    let credential = download_query(&spec, Some("user"), key())
        .expect("no refusal")
        .expect("a credential");
    assert!(credential.admits(&target));
    assert_eq!(
        download_authorization(&spec, &target, Some("user"), "the-key").expect("no refusal"),
        None,
        "the credential went out as a header as well"
    );
    for elsewhere in [
        "https://d1.seedr.cc/getfile.php",
        "https://cdn.foreign.test/getfile.php",
        "https://www.seedr.cc.evil.test/getfile.php",
        "http://www.seedr.cc/getfile.php",
        "https://www.seedr.cc:8443/getfile.php",
    ] {
        assert!(!credential.admits(&url(elsewhere)), "{elsewhere}");
    }
}

/// Neither of the other rows makes one, nor a kind whose secret is not the credential.
#[test]
fn only_a_query_row_makes_a_query_credential() {
    let mut cookies = query_provider(&["www.seedr.cc"]);
    assert!(transfers_by_query(&cookies));
    cookies.credentials = CredentialKind::ApiKeyOrCookies;
    for spec in [basic_provider(true, &["www.seedr.cc"]), cookies] {
        assert!(!transfers_by_query(&spec));
        assert!(
            download_query(&spec, Some("user"), key())
                .expect("no refusal")
                .is_none()
        );
    }
}

#[test]
fn a_query_credential_without_a_user_name_is_refused() {
    let spec = query_provider(&["www.seedr.cc"]);
    for username in [None, Some("")] {
        let failure = download_query(&spec, username, key()).expect_err("half a credential");
        assert_eq!(failure.code.as_deref(), Some("plugin.username_missing"));
        assert!(!failure.message.contains("the-key"), "{}", failure.message);
    }
}

/// A provider belongs to the plugin whose manifest carries its row, and to no other.
#[test]
fn a_provider_belongs_to_the_plugin_that_carries_its_row() {
    crate::native::register_bundled_providers_for_tests();
    let mega: rd_core::PluginId = "019d0000-0000-7000-8000-000000000132"
        .parse()
        .expect("plugin id");
    assert!(super::is_plugin_of_provider(mega, "mega"));
    assert!(!super::is_plugin_of_provider(mega, "seedr"));
    assert!(!super::is_plugin_of_provider(mega, "unknown"));
}
