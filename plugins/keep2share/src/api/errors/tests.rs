use serde_json::json;

use super::*;
use plugin_common::FailureKind::{
    AccountInvalid, AuthRequired, CaptchaFailed, IpBlocked, NeedsCaptcha, Offline, Permanent,
    RateLimited, Transient, Unsupported,
};

fn failure(answer: &Value) -> ApiFailure {
    error_from_probe(&ErrorProbe::from_json(answer))
        .unwrap_or_else(|| panic!("no failure: {answer}"))
}

fn check(answer: &Value, kind: &ErrorKind, code: &str) {
    let failure = failure(answer);
    assert_eq!((&failure.kind, failure.code), (kind, code), "{answer}");
}

fn refused(http: i64, code: &Value) -> Value {
    json!({"status": "error", "code": http, "errorCode": code, "message": "Text"})
}

#[test]
fn every_known_number() {
    for (http, code, kind, message) in [
        (
            406,
            1,
            RateLimited(Some(7200)),
            messages::DOWNLOAD_LIMIT_REACHED.0,
        ),
        (
            406,
            2,
            RateLimited(Some(7200)),
            messages::TRAFFIC_EXHAUSTED.0,
        ),
        (406, 3, AuthRequired, messages::PREMIUM_REQUIRED.0),
        (400, 4, Permanent, messages::API_ERROR),
        (403, 10, AccountInvalid, messages::SESSION_INVALID.0),
        (403, 11, AccountInvalid, messages::SESSION_INVALID.0),
        (406, 20, Offline, messages::FILE_OFFLINE.0),
        (406, 21, Transient(Some(1200)), messages::FILE_NOT_READY.0),
        (406, 22, Offline, messages::FILE_OFFLINE.0),
        (406, 23, Unsupported, messages::API_ERROR),
        (406, 30, NeedsCaptcha, messages::LOGIN_CAPTCHA.0),
        (406, 31, CaptchaFailed, messages::CAPTCHA_REJECTED.0),
        (406, 33, AccountInvalid, messages::LOGIN_CAPTCHA.0),
        (406, 40, CaptchaFailed, messages::FILE_NOT_READY.0),
        (406, 41, IpBlocked(Some(1200)), messages::DOWNLOAD_WAIT.0),
        (406, 42, Transient(Some(1200)), messages::FILE_NOT_READY.0),
        (406, 43, AuthRequired, messages::PREMIUM_REQUIRED.0),
        (403, 70, AccountInvalid, messages::BAD_CREDENTIALS.0),
        (403, 71, RateLimited(Some(3600)), messages::FLOOD.0),
        (403, 72, AccountInvalid, messages::API_ERROR),
        (
            403,
            73,
            IpBlocked(Some(7200)),
            messages::NETWORK_RESTRICTED.0,
        ),
        (403, 74, Transient(Some(3600)), messages::API_ERROR),
        (403, 75, AccountInvalid, messages::SESSION_INVALID.0),
        (403, 76, AccountInvalid, messages::API_ERROR),
        (
            403,
            77,
            IpBlocked(Some(7200)),
            messages::NETWORK_RESTRICTED.0,
        ),
    ] {
        check(&refused(http, &json!(code)), &kind, message);
        check(&refused(http, &json!(code.to_string())), &kind, message);
    }
}

#[test]
fn two_and_three_can_blame_the_request() {
    for code in [2, 3] {
        check(&refused(400, &json!(code)), &Permanent, messages::API_ERROR);
        let answer = json!({"errorCode": code, "message": "Incorrect PARAM value"});
        check(&answer, &Permanent, messages::API_ERROR);
    }
}

fn unavailable_for(errors: &Value) -> Value {
    json!({"status": "error", "code": 406, "errorCode": 21, "message": "Text", "errors": errors})
}

#[test]
fn documented_reasons_count_wherever_the_cause_is_open() {
    for (code, kind, message) in [
        (1, RateLimited(Some(7200)), messages::DOWNLOAD_LIMIT_REACHED),
        (2, RateLimited(Some(7200)), messages::TRAFFIC_EXHAUSTED),
        (3, AuthRequired, messages::PREMIUM_REQUIRED),
        (7, AuthRequired, messages::PREMIUM_REQUIRED),
        (8, Permanent, messages::PRIVATE_FILE),
        (9, AuthRequired, messages::NO_ACCESS),
    ] {
        for outer in [
            json!(21),
            json!(42),
            json!(41),
            json!(999),
            json!("new_name"),
            json!(null),
        ] {
            let mut answer = unavailable_for(&json!([{"code": code, "message": "x"}]));
            answer["errorCode"] = outer;
            check(&answer, &kind, message.0);
        }
    }
    // An outer code that says what is wrong keeps its meaning.
    let mut gone = unavailable_for(&json!([{"code": 7}]));
    gone["errorCode"] = json!(20);
    check(&gone, &Offline, messages::FILE_OFFLINE.0);
}

#[test]
fn several_reasons_count_in_any_order() {
    for errors in [
        json!([{"code": 1}, {"code": 7}]),
        json!([{"code": 7}, {"code": 1}]),
    ] {
        check(
            &unavailable_for(&errors),
            &AuthRequired,
            messages::PREMIUM_REQUIRED.0,
        );
    }
    let (short, long) = (
        json!({"code": 1, "timeRemaining": "60"}),
        json!({"code": 2}),
    );
    for errors in [json!([short, long]), json!([long, short])] {
        check(
            &unavailable_for(&errors),
            &RateLimited(Some(7200)),
            messages::TRAFFIC_EXHAUSTED.0,
        );
    }
}

#[test]
fn undocumented_reasons_are_passed_on() {
    for errors in [
        json!([{"code": 5, "message": "Grund \u{fc}"}]),
        json!(["Grund \u{fc}"]),
    ] {
        let failure = failure(&unavailable_for(&errors));
        assert_eq!(failure.kind, Transient(Some(PAUSE)));
        assert_eq!(failure.message, messages::api_error(21, "Grund \u{fc}"));
        assert_eq!(
            failure.params,
            [
                ("api_status", "21".to_owned()),
                ("message", "Grund \u{fc}".to_owned())
            ]
        );
    }
    for errors in [json!(null), json!([]), json!("x"), json!([null, 5, {}])] {
        check(
            &unavailable_for(&errors),
            &Transient(Some(PAUSE)),
            messages::FILE_NOT_READY.0,
        );
    }
}

#[test]
fn a_stated_time_is_used() {
    for (time, seconds) in [
        (json!("123.45"), 124),
        (json!("30"), 30),
        (json!(45.5), 46),
        (json!("99999999999999999999999"), 86_400),
        // Unusable: our own wait.
        (json!("0"), PAUSE),
        (json!("-20"), PAUSE),
        (json!("bald"), PAUSE),
        (json!(""), PAUSE),
        (json!(null), PAUSE),
    ] {
        let answer = json!({"status": "error", "code": 406, "errorCode": 41, "errors": [{"timeRemaining": time}]});
        check(
            &answer,
            &IpBlocked(Some(seconds)),
            messages::DOWNLOAD_WAIT.0,
        );
    }
}

#[test]
fn a_time_beside_an_unknown_reason_spends_no_try() {
    let wait = RateLimited(Some(90));
    for reason in [
        json!({"timeRemaining": "90"}),
        json!({"code": 5, "timeRemaining": "90"}),
    ] {
        for (outer, code) in [
            (json!(21), messages::DOWNLOAD_WAIT.0),
            (json!(42), messages::DOWNLOAD_WAIT.0),
            (json!(74), messages::API_ERROR),
            (json!(999), messages::API_ERROR),
            (json!("new_name"), messages::API_ERROR),
            (json!(null), messages::API_ERROR),
        ] {
            let mut answer = unavailable_for(&json!([reason]));
            answer["errorCode"] = outer;
            check(&answer, &wait, code);
        }
    }
    let told = unavailable_for(&json!([{"code": 5, "message": "Grund", "timeRemaining": "90"}]));
    check(&told, &wait, messages::API_ERROR);
    // Beside a known limit the longer time counts, and a lasting reason still decides.
    let long = json!({"code": 5, "timeRemaining": "900"});
    let limit = json!([{"code": 1, "timeRemaining": "60"}, long]);
    check(
        &unavailable_for(&limit),
        &RateLimited(Some(900)),
        messages::DOWNLOAD_LIMIT_REACHED.0,
    );
    let premium = json!([long, {"code": 7}]);
    check(
        &unavailable_for(&premium),
        &AuthRequired,
        messages::PREMIUM_REQUIRED.0,
    );
}

#[test]
fn names_instead_of_numbers() {
    check(
        &refused(400, &json!("captcha_need_wait")),
        &IpBlocked(Some(1200)),
        messages::FLOOD.0,
    );
    check(
        &refused(400, &json!("CAPTCHA_need_wait_daily")),
        &IpBlocked(Some(7200)),
        messages::FLOOD.0,
    );
    let timed =
        json!({"errorCode": "captcha_need_wait_daily", "errors": [{"timeRemaining": "600.0"}]});
    check(&timed, &IpBlocked(Some(600)), messages::FLOOD.0);

    let unknown = failure(&refused(400, &json!("Etwas_neues_\u{fc}")));
    assert_eq!(
        (unknown.kind, unknown.code),
        (Transient(None), messages::API_ERROR)
    );
    assert_eq!(
        unknown.params,
        [
            ("api_status", "400".to_owned()),
            ("message", "etwas_neues_\u{fc}: Text".to_owned())
        ]
    );
    for code in [
        json!(true),
        json!([1]),
        json!({"a": 1}),
        json!(1.5),
        json!(u64::MAX),
        json!(""),
    ] {
        check(&refused(406, &code), &Transient(None), messages::API_ERROR);
    }
}

#[test]
fn unknown_numbers_are_passed_on() {
    for code in [0, 5, 64, 999, -1, i64::MAX, i64::MIN] {
        let failure = failure(&refused(406, &json!(code)));
        assert_eq!(
            (failure.kind, failure.code),
            (Transient(None), messages::API_ERROR)
        );
        assert_eq!(failure.message, messages::api_error(code, "Text"));
        assert_eq!(
            failure.params,
            [
                ("api_status", code.to_string()),
                ("message", "Text".to_owned())
            ]
        );
    }
}

#[test]
fn errors_without_an_error_code() {
    for (http, kind, message) in [
        (json!(401), AccountInvalid, messages::SESSION_INVALID.0),
        (json!(403), AccountInvalid, messages::SESSION_INVALID.0),
        (json!(429), RateLimited(Some(1200)), messages::FLOOD.0),
        (json!(503), Transient(None), messages::SERVER_ERROR.0),
        (json!(400), Transient(None), messages::API_ERROR),
    ] {
        check(&json!({"code": http}), &kind, message);
        check(
            &json!({"status": "error", "code": http, "errorCode": null}),
            &kind,
            message,
        );
    }
    check(
        &json!({"status": "ERROR"}),
        &Transient(None),
        messages::API_ERROR,
    );
}

#[test]
fn success_is_no_failure() {
    for answer in [
        json!({"status": "success", "code": 200}),
        json!({"status": "Success"}),
        json!({"code": 200, "errorCode": 0}),
        json!({"code": 200, "errorCode": null}),
        json!({}),
        json!([]),
        json!(null),
        json!("text"),
    ] {
        assert_eq!(
            error_from_probe(&ErrorProbe::from_json(&answer)),
            None,
            "{answer}"
        );
    }
}

#[test]
fn bare_statuses() {
    for (status, message) in [
        (400, messages::INVALID_RESPONSE),
        (403, messages::NETWORK_RESTRICTED),
        (406, messages::FILE_NOT_READY),
        (416, messages::INVALID_RESPONSE),
        (423, messages::INVALID_RESPONSE),
    ] {
        for (retry_after, seconds) in [
            (None, PAUSE),
            (Some(0), PAUSE),
            (Some(45), 45),
            (Some(u64::MAX), 86_400),
        ] {
            let expected = ApiFailure::new(Transient(Some(seconds)), message);
            assert_eq!(
                bare_http_status(status, retry_after),
                Some(expected),
                "{status}"
            );
        }
    }
    for status in [0, 200, 401, 404, 410, 429, 451, 500, 503, u16::MAX] {
        assert_eq!(bare_http_status(status, Some(45)), None, "{status}");
    }
}
