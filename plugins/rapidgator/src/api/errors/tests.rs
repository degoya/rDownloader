use super::Call::{Download, FileInfo, Login};
use super::*;
use plugin_common::FailureKind::{AccountInvalid, AuthRequired, Offline, RateLimited, Transient};

const CALLS: [Call; 3] = [Login, FileInfo, Download];

fn failure(status: i64, details: &str, call: Call) -> ApiFailure {
    error_from_envelope(Some(status), Some(details), call)
        .unwrap_or_else(|| panic!("no failure: {status} {details}"))
}

#[test]
fn every_known_text() {
    let pause = Some(PAUSE);
    for (call, status, details, kind, message) in [
        (
            Login,
            401,
            "Error: Login or password is wrong",
            AccountInvalid,
            messages::BAD_CREDENTIALS,
        ),
        (
            Login,
            401,
            "Error: Invalid auth code",
            AccountInvalid,
            messages::TWO_FACTOR_REQUIRED,
        ),
        (
            Login,
            401,
            "Error: Please wait",
            RateLimited(pause),
            messages::LOGIN_THROTTLED,
        ),
        (
            FileInfo,
            401,
            "Error: Session not exist",
            AccountInvalid,
            messages::SESSION_INVALID,
        ),
        (
            Download,
            403,
            "Error: Session not exist",
            AccountInvalid,
            messages::SESSION_INVALID,
        ),
        (
            FileInfo,
            404,
            "Error: File not found",
            Offline,
            messages::FILE_OFFLINE,
        ),
        (
            Download,
            404,
            "Error: File not found",
            Transient(pause),
            messages::DOWNLOAD_404_UNTRUSTED,
        ),
        (
            FileInfo,
            404,
            "Fichier supprim\u{e9}",
            Offline,
            messages::FILE_OFFLINE,
        ),
        (
            Download,
            404,
            "Fichier supprim\u{e9}",
            Transient(pause),
            messages::DOWNLOAD_404_UNTRUSTED,
        ),
        (FileInfo, 404, "", Offline, messages::FILE_OFFLINE),
        (
            Download,
            404,
            "",
            Transient(pause),
            messages::DOWNLOAD_404_UNTRUSTED,
        ),
    ] {
        for text in [
            details.to_owned(),
            details.to_uppercase(),
            details.replace(' ', "\n "),
        ] {
            assert_eq!(
                failure(status, &text, call),
                ApiFailure::new(kind.clone(), message),
                "{text}"
            );
        }
    }
}

#[test]
fn a_refused_login_does_not_send_the_password_again() {
    for details in [
        "Error: Login or password is wrong",
        "Login or password is wrong. Please wait 5 minutes",
        "Error: Session not exist",
        "Error: File not found",
        "Mot de passe incorrect",
        "",
    ] {
        for status in [0, 400, 401, 403, 404, 423] {
            let failure = failure(status, details, Login);
            assert_eq!(failure.kind, AccountInvalid, "{status} {details}");
            assert_ne!(
                failure.code,
                messages::SESSION_INVALID.0,
                "{status} {details}"
            );
        }
    }
}

#[test]
fn a_401_without_a_password_is_the_session() {
    for call in [FileInfo, Download] {
        for details in [
            "Error: Login or password is wrong",
            "Etwas Neues",
            "Please wait",
            "",
        ] {
            assert_eq!(
                failure(401, details, call).code,
                messages::SESSION_INVALID.0,
                "{details}"
            );
        }
    }
}

#[test]
fn a_throttled_login_uses_the_stated_time() {
    for (details, seconds) in [
        ("Please wait 5 minutes", 300),
        (
            "Too often. Please wait 99999999999999999999999 hours",
            86_400,
        ),
        ("Please wait 0 seconds", PAUSE),
        ("Please wait -", PAUSE),
    ] {
        let expected = ApiFailure::new(RateLimited(Some(seconds)), messages::LOGIN_THROTTLED);
        assert_eq!(failure(403, details, Login), expected, "{details}");
    }
    // Elsewhere the text is new to us: shown, with its time.
    let elsewhere = failure(403, "Please wait 5 minutes", Download);
    assert_eq!(
        (elsewhere.kind, elsewhere.code),
        (Transient(Some(300)), messages::API_ERROR)
    );
}

#[test]
fn a_404_about_something_else_is_not_the_file() {
    for call in [FileInfo, Download] {
        let user = failure(404, "Error: User not found", call);
        assert_eq!(
            (user.kind, user.code),
            (AccountInvalid, messages::API_ERROR)
        );
        assert_eq!(
            user.message,
            messages::api_error(404, "Error: User not found")
        );
        let wait = failure(404, "Please wait 5 minutes", call);
        assert_eq!(
            (wait.kind, wait.code),
            (Transient(Some(300)), messages::API_ERROR)
        );
        let folder = failure(404, "Error: Parent folder not found", call);
        assert_eq!(
            (folder.kind, folder.code),
            (Transient(Some(PAUSE)), messages::API_ERROR)
        );
    }
}

#[test]
fn unknown_texts_are_shown() {
    let pause = Some(PAUSE);
    for (status, at_login, later) in [
        (429, RateLimited(pause), RateLimited(pause)),
        (503, Transient(pause), Transient(pause)),
        (403, AccountInvalid, Transient(pause)),
        (423, AccountInvalid, Transient(pause)),
        (0, AccountInvalid, Transient(pause)),
        (i64::MIN, AccountInvalid, Transient(pause)),
        (i64::MAX, AccountInvalid, Transient(pause)),
    ] {
        for call in CALLS {
            let failure = failure(status, " Error: Pr\u{e4}mie n\u{f6}tig ", call);
            let kind = if call == Login { &at_login } else { &later };
            assert_eq!(
                (&failure.kind, failure.code),
                (kind, messages::API_ERROR),
                "{status}"
            );
            assert_eq!(
                failure.message,
                messages::api_error(status, "Error: Pr\u{e4}mie n\u{f6}tig")
            );
            let params = [
                ("api_status", status.to_string()),
                ("message", "Error: Pr\u{e4}mie n\u{f6}tig".to_owned()),
            ];
            assert_eq!(failure.params, params);
        }
    }
}

#[test]
fn a_status_without_a_text() {
    for call in CALLS {
        let code =
            |status| error_from_envelope(Some(status), None, call).map(|failure| failure.code);
        assert_eq!(code(429), Some(messages::RATE_LIMITED.0));
        assert_eq!(code(500), Some(messages::SERVER_ERROR.0));
        assert_eq!(code(400), Some(messages::API_ERROR));
    }
}

#[test]
fn success_is_no_failure() {
    for call in CALLS {
        assert_eq!(error_from_envelope(Some(200), None, call), None);
        assert_eq!(
            error_from_envelope(Some(200), Some("Error: File not found"), call),
            None
        );
        assert_eq!(
            error_from_envelope(None, Some("Error: File not found"), call),
            None
        );
    }
}

#[test]
fn bare_statuses() {
    for (retry_after, seconds) in [
        (None, PAUSE),
        (Some(0), PAUSE),
        (Some(45), 45),
        (Some(u64::MAX), 86_400),
    ] {
        let wait = Some(seconds);
        for (status, call, kind, code) in [
            (401, FileInfo, AccountInvalid, messages::SESSION_INVALID.0),
            (401, Download, AccountInvalid, messages::SESSION_INVALID.0),
            (403, Download, Transient(wait), messages::API_ERROR),
            (
                404,
                Download,
                Transient(wait),
                messages::DOWNLOAD_404_UNTRUSTED.0,
            ),
            (
                410,
                Download,
                Transient(wait),
                messages::DOWNLOAD_404_UNTRUSTED.0,
            ),
            (416, FileInfo, Transient(wait), messages::API_ERROR),
            (423, Download, Transient(wait), messages::API_ERROR),
            (429, Login, RateLimited(wait), messages::RATE_LIMITED.0),
            (429, Download, RateLimited(wait), messages::RATE_LIMITED.0),
            (500, Login, Transient(wait), messages::SERVER_ERROR.0),
            (599, FileInfo, Transient(wait), messages::SERVER_ERROR.0),
        ] {
            let failure = bare_http_status(status, call, retry_after);
            let failure = failure.map(|failure| (failure.kind, failure.code));
            assert_eq!(failure, Some((kind, code)), "{status} {call:?}");
        }
    }
    for (status, call) in [
        (0, Login),
        (200, Download),
        (401, Login),
        (404, FileInfo),
        (410, FileInfo),
        (451, Download),
        (600, Login),
    ] {
        assert_eq!(bare_http_status(status, call, Some(45)), None, "{status}");
    }
}

#[test]
fn a_bare_refusal_of_the_login_holds_the_account_for_a_while() {
    for status in [400, 403, 404, 410, 416, 423, 451, 499] {
        for (retry_after, seconds) in [(None, LOCK), (Some(0), LOCK), (Some(45), 45)] {
            let expected = ApiFailure::new(RateLimited(Some(seconds)), messages::LOGIN_THROTTLED);
            let failure = bare_http_status(status, Login, retry_after);
            assert_eq!(failure, Some(expected), "{status}");
        }
    }
}

#[test]
fn the_account_explains_a_refusal() {
    let premium = Some(ApiFailure::new(AuthRequired, messages::PREMIUM_REQUIRED));
    let limit = Some(ApiFailure::new(
        RateLimited(Some(ALLOWANCE)),
        messages::LIMIT_REACHED,
    ));
    for (is_premium, traffic_left, expected) in [
        (Some(false), None, &premium),
        (Some(false), Some(0), &premium),
        (Some(true), Some(0), &limit),
        (None, Some(i64::MIN), &limit),
        (Some(true), Some(1), &None),
        (Some(true), None, &None),
        (None, None, &None),
    ] {
        assert_eq!(&from_account(is_premium, traffic_left), expected);
    }
}
