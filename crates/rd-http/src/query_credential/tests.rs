//! What the credential does with addresses, headers and texts (RD-1630-08), and the fixture the
//! request and answer tests share: a provider on `127.0.0.1` and a foreign host, `localhost`.

use std::sync::Arc;

use reqwest::{Client, cookie::Jar};
use secrecy::SecretString;
use url::Url;

use super::QueryCredential;
use crate::{
    ClientContext, ClientKey, ClientPool, HttpDownloadError, ProbeResult, test_support::TestCa,
};

/// Distinctive, and with every character an address has to encode.
pub(super) const USER: &str = "canary@user 41";
pub(super) const KEY: &str = "canary+key/ %7&2f1c";
pub(super) const USER_ENCODED: &str = "canary%40user+41";
pub(super) const KEY_ENCODED: &str = "canary%2Bkey%2F+%257%262f1c";

pub(super) fn credential() -> QueryCredential {
    QueryCredential::new(
        vec!["127.0.0.1".to_owned()],
        ("userid".to_owned(), USER.to_owned()),
        ("apikey".to_owned(), SecretString::from(KEY.to_owned())),
    )
}

/// The client a transfer gets, trusting the test's own certificate authority.
pub(super) async fn client(ca: &TestCa) -> Client {
    ClientPool::default()
        .get_or_create_transfer_without_cookies(ClientContext {
            key: ClientKey {
                proxy_profile_id: None,
                account_id: None,
                cookie_ref: None,
                auth_profile_id: None,
                auth_revision: 0,
                replay_scope: None,
                tls_revision: 0,
                address_policy: None,
            },
            proxy: None,
            proxy_credentials: None,
            cookie_jar: Arc::new(Jar::default()),
            custom_ca_pem: vec![ca.pem.clone().into_bytes()],
            auth: None,
            replay_scope: None,
        })
        .await
        .expect("client")
}

pub(super) fn url(text: &str) -> Url {
    text.parse().expect("url")
}

pub(super) fn failure(error: HttpDownloadError) -> rd_core::Failure {
    match error {
        HttpDownloadError::Failure(failure) => failure,
        other => panic!("not a coded failure: {other:?}"),
    }
}

/// Neither value, raw or encoded, in anything the failure would store or show.
pub(super) fn assert_clean(what: &str, text: &str) {
    for canary in [USER, KEY, USER_ENCODED, KEY_ENCODED, "canary", "apikey="] {
        assert!(!text.contains(canary), "{what} holds {canary:?}: {text}");
    }
}

#[test]
fn only_https_and_an_exact_host_may_carry_it() {
    let credential = QueryCredential::new(
        vec!["api.example.test".to_owned()],
        ("userid".to_owned(), USER.to_owned()),
        ("apikey".to_owned(), SecretString::from(KEY.to_owned())),
    );
    assert!(credential.admits(&url("https://api.example.test/getfile.php?link=x")));
    assert!(credential.admits(&url("https://API.example.test/")));
    for other in [
        "http://api.example.test/getfile.php",
        "https://example.test/",
        "https://cdn.api.example.test/",
        "https://api.example.test.evil.test/",
        "https://evil.test/?h=api.example.test",
        "https://api.example.test@evil.test/",
        // Another port is another service, the one of http included.
        "https://api.example.test:8443/getfile.php",
        "https://api.example.test:80/getfile.php",
    ] {
        assert!(!credential.admits(&url(other)), "{other}");
    }
}

/// The rest of the query stays byte for byte: a provider may sign it.
#[test]
fn the_parameters_are_added_once_and_removed_without_touching_the_rest() {
    let credential = credential();
    let bare = url("https://127.0.0.1/getfile.php?link=https%3a%2F%2Fhost%2Ff%20x&b&c=");
    let sent = credential.attach(&bare);
    assert_eq!(
        sent.query().expect("query"),
        format!("link=https%3a%2F%2Fhost%2Ff%20x&b&c=&userid={USER_ENCODED}&apikey={KEY_ENCODED}")
    );
    assert_eq!(credential.strip(&sent), bare);
    assert_eq!(credential.attach(&sent), sent, "added a second time");
    // Somebody else's values under the two names go as well, whatever the case.
    assert_eq!(
        credential.strip(&url("https://127.0.0.1/f?UserID=1&x=2&api%6Bey=3")),
        url("https://127.0.0.1/f?x=2")
    );
    assert_eq!(
        credential.strip(&url("https://127.0.0.1/f?userid=1&apikey=3#part")),
        url("https://127.0.0.1/f#part")
    );
}

#[test]
fn a_repeated_credential_is_recognised_in_every_spelling() {
    let credential = credential();
    let twice = "canary%252Bkey%252F%2520%25257%25262f1c";
    for text in [
        KEY.to_owned(),
        format!("https://127.0.0.1/f?t={KEY_ENCODED}"),
        "https://127.0.0.1/f?t=canary%2bkey%2f%20%257%262f1c".to_owned(),
        format!("https://127.0.0.1/go?to={twice}"),
        format!("userid={USER_ENCODED}&x"),
        format!(r#"{{"userId": "{USER}"}}"#),
    ] {
        assert!(credential.holds(&text), "{text}");
    }
    for text in [
        "",
        "https://127.0.0.1/f?userid=&apikey=",
        "userid=canary%40user+410",
        "the canary%",
        "100%",
        "%zz%4",
    ] {
        assert!(!credential.holds(text), "{text}");
    }
}

/// Alone, as the pair of HTTP Basic, and inside something longer at each of the three places a
/// value can begin at in base64; in both alphabets, padded or not, and percent-encoded.
#[test]
fn a_credential_encoded_as_base64_is_recognised() {
    use base64::{Engine as _, engine::general_purpose};

    let credential = credential();
    for plain in [
        KEY.to_owned(),
        format!("{USER}:{KEY}"),
        format!("a{KEY}b"),
        format!("ab{KEY}cd"),
        format!("userid={USER}&apikey={KEY}"),
    ] {
        for encoded in [
            general_purpose::STANDARD.encode(&plain),
            general_purpose::STANDARD_NO_PAD.encode(&plain),
            general_purpose::URL_SAFE.encode(&plain),
            general_purpose::URL_SAFE_NO_PAD.encode(&plain),
        ] {
            assert!(credential.holds(&encoded), "{plain} as {encoded}");
            let target =
                url::Url::parse_with_params("https://cdn.test/f", [("t", &encoded)]).expect("url");
            assert!(credential.echoed_in(&target), "{target}");
        }
    }
    let other = general_purpose::STANDARD.encode("another value of about the same length");
    assert!(!credential.holds(&other));
}

/// What was asked without the credential stays so, and still reads the provider's answers.
#[test]
fn a_withheld_credential_goes_nowhere() {
    let own = url("https://127.0.0.1/getfile.php");
    let credential = Arc::new(credential());
    let probe = |credential_withheld| ProbeResult {
        final_url: own.clone(),
        total_bytes: None,
        accepts_ranges: false,
        etag: None,
        last_modified: None,
        content_disposition: None,
        content_type: None,
        credential_withheld,
    };
    assert!(credential.after(&probe(false)).admits(&own));
    let withheld = credential.after(&probe(true));
    assert!(!withheld.admits(&own));
    assert!(withheld.serves(&own) && withheld.holds(KEY));
    assert!(!withheld.after(&probe(false)).admits(&own), "it came back");
}

/// Two characters occur in any address, so a short value counts only behind its name.
#[test]
fn a_short_value_is_looked_for_behind_its_name_only() {
    let short = QueryCredential::new(
        vec!["127.0.0.1".to_owned()],
        ("userid".to_owned(), "7".to_owned()),
        ("apikey".to_owned(), SecretString::from("ab".to_owned())),
    );
    assert!(!short.holds("https://cdn.test/7/cab.bin?part=7"));
    assert!(!short.echoed_in(&url("https://cdn.test/7/cab.bin?part=7")));
    assert!(short.holds("https://cdn.test/f?userid=7"));
    assert!(short.holds("https://cdn.test/f?x=1&apikey=ab"));
    assert!(!short.holds("https://cdn.test/f?myuserid=7&userid=77"));
}

#[test]
fn a_probe_result_loses_the_header_values_that_repeat_it() {
    let cleaned = credential().clean(ProbeResult {
        final_url: url("https://127.0.0.1/f"),
        total_bytes: Some(7),
        accepts_ranges: true,
        etag: Some(format!("\"{KEY}\"")),
        last_modified: Some("Tue, 22 Dec 2026 10:00:00 GMT".to_owned()),
        content_disposition: Some(format!(
            "attachment; filename=\"userid={USER_ENCODED}.bin\""
        )),
        content_type: Some("application/octet-stream".to_owned()),
        credential_withheld: false,
    });
    assert_eq!(cleaned.etag, None);
    assert_eq!(cleaned.content_disposition, None);
    assert!(cleaned.last_modified.is_some() && cleaned.content_type.is_some());
    assert_eq!(cleaned.total_bytes, Some(7));
}

#[test]
fn a_failure_that_repeats_it_keeps_its_kind_and_code_only() {
    let credential = credential();
    let quoted = rd_core::Failure::coded(
        rd_core::FailureKind::Permanent,
        "download.not_a_file",
        format!("The server returned text/{KEY}"),
    )
    .with_param("content_type", format!("text/{KEY_ENCODED}"))
    .with_param("other", "kept");
    let scrubbed = failure(credential.scrub(quoted.into()));
    assert_eq!(scrubbed.code.as_deref(), Some("download.not_a_file"));
    assert_eq!(scrubbed.params["other"], "kept");
    assert_clean("the failure", &format!("{scrubbed:?}"));

    let internal = credential.scrub(anyhow::anyhow!("reading {KEY}").into());
    assert_clean("the internal error", &format!("{internal:?}"));
}

#[test]
fn its_debug_text_names_the_parameters_and_no_value() {
    let text = format!("{:?}", credential());
    assert!(
        text.contains("userid") && text.contains("127.0.0.1"),
        "{text}"
    );
    assert_clean("the debug text", &text);
}
