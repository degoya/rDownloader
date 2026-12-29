use serde_json::json;

use super::*;
use plugin_common::FailureKind::{
    AccountInvalid, AuthRequired, Offline, Permanent, RateLimited, Transient, Unsupported,
};

fn check(text: &str, has_link: bool, kind: &ErrorKind, message: Message) {
    let failure = classify_message(text, has_link);
    assert_eq!((&failure.kind, failure.code), (kind, message.0), "{text}");
    assert_eq!(failure.message, message.1);
    assert_eq!(failure.params, Vec::new());
}

#[test]
fn texts_about_the_account() {
    for (text, kind, message) in [
        (
            "account has exceeded the daily quota",
            RateLimited(Some(7200)),
            messages::LIMIT_REACHED,
        ),
        (
            "you have reached max download limit of",
            RateLimited(Some(7200)),
            messages::LIMIT_REACHED,
        ),
        (
            "you have reached max download request",
            RateLimited(Some(1200)),
            messages::TOO_MANY_REQUESTS,
        ),
        (
            "your account has expired",
            AccountInvalid,
            messages::ACCOUNT_EXPIRED,
        ),
        (
            "please upgrade to elite membership",
            AuthRequired,
            messages::PREMIUM_REQUIRED,
        ),
        (
            "incorrect username or password",
            AccountInvalid,
            messages::BAD_CREDENTIALS,
        ),
        (
            "two-factor verification required",
            AccountInvalid,
            messages::TWO_FACTOR_REQUIRED,
        ),
    ] {
        for has_link in [true, false] {
            check(text, has_link, &kind, message);
            check(
                &format!("  \u{dc} {} 5 GB!", text.to_uppercase()),
                has_link,
                &kind,
                message,
            );
        }
    }
}

#[test]
fn texts_about_a_link() {
    for (text, kind, message) in [
        ("file deleted on", Offline, messages::FILE_OFFLINE),
        ("file not found", Offline, messages::FILE_OFFLINE),
        (
            "this file requires password",
            Permanent,
            messages::PASSWORD_PROTECTED,
        ),
        (
            "no server available for this filehost",
            Transient(Some(1200)),
            messages::HOST_UNAVAILABLE,
        ),
        (
            "invalid file url format",
            Unsupported,
            messages::INVALID_LINK_FORMAT,
        ),
        ("not supported", Unsupported, messages::HOST_UNSUPPORTED),
    ] {
        check(text, true, &kind, message);
        check(
            &text.to_uppercase().replace(' ', " \n"),
            true,
            &kind,
            message,
        );
        assert_eq!(
            classify_message(text, false).code,
            messages::API_ERROR,
            "{text} without a link"
        );
    }
}

#[test]
fn overlaps_have_a_fixed_winner() {
    let quota = RateLimited(Some(ALLOWANCE));
    check(
        "You have reached max download limit of 5 GB, please upgrade to Elite membership",
        true,
        &quota,
        messages::LIMIT_REACHED,
    );
    check(
        "Your account has expired, please upgrade to Elite membership",
        true,
        &AccountInvalid,
        messages::ACCOUNT_EXPIRED,
    );
    check(
        "Invalid file URL format: not supported",
        true,
        &Unsupported,
        messages::INVALID_LINK_FORMAT,
    );
    check(
        "File not found or not supported",
        true,
        &Offline,
        messages::FILE_OFFLINE,
    );
}

#[test]
fn only_a_request_limit_takes_a_time_from_the_text() {
    let requests = "You have reached max download request, try again in";
    check(
        &format!("{requests} 5 minutes"),
        true,
        &RateLimited(Some(300)),
        messages::TOO_MANY_REQUESTS,
    );
    check(
        &format!("{requests} 99999999999999999999 hours"),
        true,
        &RateLimited(Some(86_400)),
        messages::TOO_MANY_REQUESTS,
    );
    let window = "You have reached max download request of 10 in 24 hours";
    check(
        window,
        true,
        &RateLimited(Some(PAUSE)),
        messages::TOO_MANY_REQUESTS,
    );
    let limit = "You have reached max download limit of 5 GB in 24 hours";
    check(
        limit,
        true,
        &RateLimited(Some(ALLOWANCE)),
        messages::LIMIT_REACHED,
    );
}

#[test]
fn unknown_texts_are_passed_on() {
    for text in ["St\u{f6}rung 087", "", "<b"] {
        let failure = classify_message(&format!(" {text} "), true);
        assert_eq!(
            (failure.kind, failure.code),
            (Transient(None), messages::API_ERROR)
        );
        assert_eq!(failure.message, messages::api_error(text));
        assert_eq!(failure.params, [("message", text.to_owned())]);
    }
}

#[test]
fn success_has_no_message() {
    assert_eq!(error_message(Some("OK"), None), None);
    assert_eq!(error_message(Some("ok"), Some(&json!("ignored"))), None);
    assert_eq!(error_message(None, None), None);
    for nothing in [json!(null), json!(false), json!(""), json!([]), json!({})] {
        assert_eq!(error_message(None, Some(&nothing)), None, "{nothing}");
    }
}

#[test]
fn errors_of_any_shape_become_text() {
    for (error, expected) in [
        (json!(" File not found "), "File not found"),
        (json!(87), "87"),
        (json!(["a", ["b", null]]), "a; b"),
        (json!({"code": 5, "message": "c"}), "5; c"),
    ] {
        assert_eq!(
            error_message(Some("ERROR"), Some(&error)).as_deref(),
            Some(expected)
        );
        assert_eq!(error_message(None, Some(&error)).as_deref(), Some(expected));
    }
    let silent = Some("no reason given (status ERROR)".to_owned());
    assert_eq!(error_message(Some("ERROR"), None), silent);
    assert_eq!(error_message(Some("ERROR"), Some(&json!(true))), silent);
}

#[test]
fn only_too_early_is_unusual() {
    for (retry_after, seconds) in [
        (None, PAUSE),
        (Some(0), PAUSE),
        (Some(45), 45),
        (Some(u64::MAX), 86_400),
    ] {
        let expected = ApiFailure::new(Transient(Some(seconds)), messages::SERVER_ERROR);
        assert_eq!(bare_http_status(425, retry_after), Some(expected));
    }
    for status in [0, 200, 400, 401, 404, 424, 426, 429, 500, u16::MAX] {
        assert_eq!(bare_http_status(status, Some(45)), None, "{status}");
    }
}
