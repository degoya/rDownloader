//! Recorded answers of the API and what the queue makes of them, and the bare HTTP status.

use super::*;
use crate::api::{ErrorProbe, error_from_probe};

fn classified(json: &str) -> Option<(&'static str, ErrorKind)> {
    let answer = serde_json::from_str(json).expect("JSON");
    error_from_probe(&ErrorProbe::from_json(&answer)).map(|failure| (failure.code, failure.kind))
}

#[test]
fn an_absent_status_and_a_success_are_no_error() {
    for answer in [
        "{}",
        r#"{"status":"success","code":200}"#,
        r#"{"available_traffic":123456,"account_expires":false}"#,
    ] {
        assert_eq!(classified(answer), None, "{answer}");
    }
}

#[test]
fn recorded_errors_reach_their_code() {
    let pause = Some(1200);
    for (answer, code, kind) in [
        (
            r#"{"status":"error","code":400,"message":"captcha need wait","errorCode":"captcha_need_wait"}"#,
            messages::FLOOD.0,
            ErrorKind::IpBlocked(pause),
        ),
        (
            r#"{"status":"error","code":400,"message":"captcha need wait daily","errorCode":"captcha_need_wait_daily"}"#,
            messages::FLOOD.0,
            ErrorKind::IpBlocked(Some(7200)),
        ),
        (
            r#"{"status":"error","code":406,"errorCode":20}"#,
            messages::FILE_OFFLINE.0,
            ErrorKind::Offline,
        ),
        // `code` follows the HTTP statuses, so a 20 in it is not error 20.
        (
            r#"{"status":"error","code":20}"#,
            messages::API_ERROR,
            ErrorKind::Transient(None),
        ),
        (
            r#"{"status":"error","code":20,"errorCode":"some_future_enum"}"#,
            messages::API_ERROR,
            ErrorKind::Transient(None),
        ),
        (
            r#"{"status":"error","code":406,"errorCode":42,"message":"File not available"}"#,
            messages::FILE_NOT_READY.0,
            ErrorKind::Transient(pause),
        ),
        (
            r#"{"status":"error","code":406,"errorCode":42,"message":"Download not available","errors":[{"code":2,"message":"Traffic limit exceed"}]}"#,
            messages::TRAFFIC_EXHAUSTED.0,
            ErrorKind::RateLimited(Some(7200)),
        ),
        (
            r#"{"status":"error","code":406,"errorCode":21,"errors":[{"code":5,"timeRemaining":"2521.000000"}]}"#,
            messages::DOWNLOAD_WAIT.0,
            ErrorKind::RateLimited(Some(2521)),
        ),
        (
            r#"{"status":"error","code":406,"errorCode":42}"#,
            messages::FILE_NOT_READY.0,
            ErrorKind::Transient(pause),
        ),
    ] {
        assert_eq!(classified(answer), Some((code, kind)), "{answer}");
    }
}

#[test]
fn a_bare_status_falls_back_to_the_shared_mapping() {
    assert!(ensure_http_status(200, None).is_ok());
    let pause = Some(1200);
    for (status, retry_after, code, kind) in [
        (
            400,
            None,
            messages::INVALID_RESPONSE.0,
            ErrorKind::Transient(pause),
        ),
        (
            401,
            None,
            messages::BAD_CREDENTIALS.0,
            ErrorKind::AccountInvalid,
        ),
        (
            403,
            None,
            messages::NETWORK_RESTRICTED.0,
            ErrorKind::Transient(pause),
        ),
        (404, None, messages::FILE_OFFLINE.0, ErrorKind::Permanent),
        (
            418,
            None,
            messages::INVALID_RESPONSE.0,
            ErrorKind::Transient(pause),
        ),
        (
            429,
            None,
            messages::FLOOD.0,
            ErrorKind::RateLimited(Some(60)),
        ),
        (
            429,
            Some(90),
            messages::FLOOD.0,
            ErrorKind::RateLimited(Some(90)),
        ),
        (451, None, messages::FILE_OFFLINE.0, ErrorKind::Offline),
        (
            503,
            None,
            messages::SERVER_ERROR.0,
            ErrorKind::Transient(Some(300)),
        ),
    ] {
        let failure = ensure_http_status(status, retry_after).expect_err("a refusal");
        assert_eq!((failure.code, failure.kind), (code, kind), "{status}");
    }
}
