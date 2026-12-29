//! Unit tests for [`super`]; the full table of refusals has its own in `api/errors/tests.rs`.

use std::collections::HashMap;

use serde_json::json;

use plugin_common::failure::ErrorKind;

use super::*;

#[test]
fn matches_accepts_only_http_and_https() {
    assert!(matches("http"));
    assert!(matches("https"));
    assert!(!matches("ftp"));
    assert!(!matches("magnet"));
}

#[test]
fn gen_links_json_embeds_link_and_credential_templates() {
    assert_eq!(
        gen_links_json("https://example.test/f/abc"),
        r#"{"link":"https://example.test/f/abc","type":"","username":"{{username}}","password":"{{secret:linksnappy_password}}"}"#
    );
}

#[test]
fn gen_links_json_escapes_quotes_and_backslashes_in_the_link() {
    assert_eq!(
        gen_links_json(r#"https://example.test/f/"a\b"#),
        r#"{"link":"https://example.test/f/\"a\\b","type":"","username":"{{username}}","password":"{{secret:linksnappy_password}}"}"#
    );
}

#[test]
fn parse_download_url_accepts_a_well_formed_url() {
    let parsed =
        parse_download_url("https://cdn.linksnappy.com/dl/tok/release.rar").expect("valid URL");
    assert_eq!(
        parsed.as_str(),
        "https://cdn.linksnappy.com/dl/tok/release.rar"
    );
}

#[test]
fn parse_download_url_rejects_a_malformed_url() {
    let failure = parse_download_url("not a url").expect_err("malformed URL");
    assert!(matches!(failure.kind, ErrorKind::Permanent));
    assert_eq!(failure.code, messages::INVALID_URL);
    assert!(failure.params.iter().any(|(name, _)| *name == "error"));
}

#[test]
fn error_from_envelope_is_none_for_ok_status() {
    assert!(error_from_envelope(Some("OK"), None, true).is_none());
    assert!(error_from_envelope(Some("ok"), None, true).is_none());
}

#[test]
fn error_from_envelope_is_none_when_status_and_error_are_absent() {
    assert!(error_from_envelope(None, None, true).is_none());
}

#[test]
fn error_from_envelope_uses_the_string_error_verbatim() {
    let error = json!("Incorrect Username or Password");
    let failure = error_from_envelope(Some("ERROR"), Some(&error), true).expect("failure");
    assert_eq!(failure.code, messages::BAD_CREDENTIALS.0);
}

#[test]
fn error_from_envelope_names_the_status_for_an_error_without_words() {
    let error = json!({"unexpected": true});
    let failure = error_from_envelope(Some("ERROR"), Some(&error), true).expect("failure");
    assert_eq!(failure.code, messages::API_ERROR);
    assert!(failure.message.contains("no reason given (status ERROR)"));
}

#[test]
fn error_from_envelope_reads_error_without_a_status() {
    let error = json!("File not found");
    let failure = error_from_envelope(None, Some(&error), true).expect("failure");
    assert_eq!(failure.code, messages::FILE_OFFLINE.0);
}

/// The known texts as the service words them, and what each amounts to.
#[test]
fn known_texts_reach_their_code() {
    for (message, code, kind) in [
        (
            "Two-Factor Verification Required",
            messages::TWO_FACTOR_REQUIRED,
            ErrorKind::AccountInvalid,
        ),
        (
            "No server available for this filehost, Please retry after few minutes",
            messages::HOST_UNAVAILABLE,
            ErrorKind::Transient(Some(1200)),
        ),
        (
            "You have reached max download request",
            messages::TOO_MANY_REQUESTS,
            ErrorKind::RateLimited(Some(1200)),
        ),
        (
            "You have reached max download limit of 10GB",
            messages::LIMIT_REACHED,
            ErrorKind::RateLimited(Some(7200)),
        ),
        (
            "Invalid file URL format.",
            messages::INVALID_LINK_FORMAT,
            ErrorKind::Unsupported,
        ),
        ("File not found", messages::FILE_OFFLINE, ErrorKind::Offline),
        (
            "File deleted on 2024-01-01",
            messages::FILE_OFFLINE,
            ErrorKind::Offline,
        ),
        (
            "Your Account has Expired, Please extend it",
            messages::ACCOUNT_EXPIRED,
            ErrorKind::AccountInvalid,
        ),
        (
            "This file requires password",
            messages::PASSWORD_PROTECTED,
            ErrorKind::Permanent,
        ),
        (
            "This file requires password to open",
            messages::PASSWORD_PROTECTED,
            ErrorKind::Permanent,
        ),
        (
            "Please upgrade to Elite membership",
            messages::PREMIUM_REQUIRED,
            ErrorKind::AuthRequired,
        ),
        (
            "Incorrect Username or Password",
            messages::BAD_CREDENTIALS,
            ErrorKind::AccountInvalid,
        ),
        (
            "Account has exceeded the daily quota",
            messages::LIMIT_REACHED,
            ErrorKind::RateLimited(Some(7200)),
        ),
        (
            "This host is not supported",
            messages::HOST_UNSUPPORTED,
            ErrorKind::Unsupported,
        ),
    ] {
        let failure = classify_message(message, true);
        assert_eq!((failure.code, failure.kind), (code.0, kind), "{message}");
    }
}

#[test]
fn an_unknown_text_is_shown_and_tried_again() {
    for has_link in [true, false] {
        let failure = classify_message("Something LinkSnappy has never said before", has_link);
        assert_eq!(failure.kind, ErrorKind::Transient(None), "{has_link}");
        assert_eq!(failure.code, messages::API_ERROR, "{has_link}");
        assert!(
            failure
                .message
                .contains("Something LinkSnappy has never said before")
        );
    }
}

#[test]
fn is_premium_treats_lifetime_and_numeric_epochs_as_premium() {
    assert!(is_premium(Some(&json!("lifetime"))));
    assert!(is_premium(Some(&json!("2177388000"))));
    assert!(is_premium(Some(&json!(1_999_999_999_i64))));
    assert!(!is_premium(Some(&json!("expired"))));
    assert!(!is_premium(Some(&json!("EXPIRED"))));
    assert!(!is_premium(None));
}

#[test]
fn subscription_reports_lifetime_expired_and_elite() {
    assert_eq!(
        subscription(Some(&json!("lifetime"))),
        Subscription::Lifetime
    );
    assert_eq!(subscription(Some(&json!("expired"))), Subscription::Expired);
    assert_eq!(
        subscription(Some(&json!(1_999_999_999_i64))),
        Subscription::Elite
    );
    assert_eq!(subscription(None), Subscription::Unknown);
}

#[test]
fn traffic_left_treats_unlimited_string_as_none() {
    assert_eq!(traffic_left(Some(&json!("unlimited"))), None);
    assert_eq!(traffic_left(None), None);
}

#[test]
fn traffic_left_clamps_negative_values_to_zero() {
    assert_eq!(traffic_left(Some(&json!(-5))), Some(0));
    assert_eq!(traffic_left(Some(&json!(1024))), Some(1024));
}

#[test]
fn merge_hosters_flattens_domains_and_lowercase_aliases_dedupes_and_sorts() {
    let mut entries = HashMap::new();
    entries.insert(
        "Rapidgator.net".to_owned(),
        HostEntry {
            alias: vec!["RG.TO".to_owned(), "rapidgator.asia".to_owned()],
        },
    );
    entries.insert(
        "1fichier.com".to_owned(),
        HostEntry {
            alias: vec!["1fichier.com".to_owned(), " ".to_owned()],
        },
    );
    assert_eq!(
        merge_hosters(entries),
        vec![
            "1fichier.com".to_owned(),
            "rapidgator.asia".to_owned(),
            "rapidgator.net".to_owned(),
            "rg.to".to_owned(),
        ]
    );
}

#[test]
fn ensure_http_status_maps_common_statuses() {
    assert!(ensure_http_status(200, None).is_ok());
    let unauthorized = ensure_http_status(401, None).expect_err("401");
    assert!(matches!(unauthorized.kind, ErrorKind::AccountInvalid));
    assert_eq!(unauthorized.code, messages::BAD_CREDENTIALS.0);
    let not_found = ensure_http_status(404, None).expect_err("404");
    assert!(matches!(not_found.kind, ErrorKind::Permanent));
    let deleted = ensure_http_status(410, None).expect_err("410");
    assert!(matches!(deleted.kind, ErrorKind::Permanent));
    let caching = ensure_http_status(425, None).expect_err("425");
    assert!(matches!(caching.kind, ErrorKind::Transient(Some(1200))));
    let rate_limited = ensure_http_status(429, None).expect_err("429");
    assert!(matches!(
        rate_limited.kind,
        ErrorKind::RateLimited(Some(60))
    ));
    let waited = ensure_http_status(429, Some(120)).expect_err("429");
    assert!(matches!(waited.kind, ErrorKind::RateLimited(Some(120))));
    let removed = ensure_http_status(451, None).expect_err("451");
    assert!(matches!(removed.kind, ErrorKind::Offline));
    let server_error = ensure_http_status(503, None).expect_err("503");
    assert!(matches!(server_error.kind, ErrorKind::Transient(Some(300))));
    let other = ensure_http_status(418, None).expect_err("418");
    assert!(matches!(other.kind, ErrorKind::Permanent));
    assert_eq!(other.code, messages::HTTP_ERROR);
}
