//! What an error of the Rapidgator API (v2) means for the queue.
//!
//! Written from: the provider's API description (rapidgator.net/article/api, saved on 2026-12-28)
//! and, for the throttled login, our own observation (issue #74). The description asks programs to
//! show `details` to the user and to stop after three tries. The queue counts them (`rd-scheduler`,
//! `retry/per_hoster.rs`); this module waits long between them, and a password the API has refused
//! is not sent again. The provider states no waiting time: all waits are our
//! choice.

use crate::messages;
use plugin_common::FailureKind as ErrorKind;
use plugin_common::failure::ApiFailure;
use plugin_common::page_text::single_spaced;
use plugin_common::waits::{ALLOWANCE, LOCK, PAUSE, accept, duration_after};

/// The request that was answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Call {
    /// `user/login`, the only one that sends the password.
    Login,
    /// `file/info`, with the session.
    FileInfo,
    /// `file/download`, with the session, right after `file/info` has confirmed the file.
    Download,
}

/// The failure in an answer, or `None` if it reports success or carries no `status`.
#[must_use]
pub(crate) fn error_from_envelope(
    status: Option<i64>,
    details: Option<&str>,
    call: Call,
) -> Option<ApiFailure> {
    let status = status.filter(|status| *status != 200)?;
    let details = details.unwrap_or("").trim();
    let text = single_spaced(&details.to_lowercase());
    let known = if call == Call::Login {
        refused_login(&text)
    } else {
        refused_session(status, details, &text, call)
    };
    let stated = duration_after(&text, "please wait");
    Some(known.unwrap_or_else(|| unexplained(status, details, call, stated)))
}

fn refused_login(text: &str) -> Option<ApiFailure> {
    // The password comes first: too many wrong ones block the address, so a request to wait in the
    // same text must not lead to another try.
    let (kind, message) = if text.contains("login or password is wrong") {
        (ErrorKind::AccountInvalid, messages::BAD_CREDENTIALS)
    } else if text.contains("invalid auth code") {
        (ErrorKind::AccountInvalid, messages::TWO_FACTOR_REQUIRED)
    } else if text.contains("please wait") {
        // Tries two and three minutes apart were still refused, so the pause is clearly longer.
        let seconds = duration_after(text, "please wait").unwrap_or(PAUSE);
        (
            ErrorKind::RateLimited(Some(seconds)),
            messages::LOGIN_THROTTLED,
        )
    } else {
        return None;
    };
    Some(ApiFailure::new(kind, message))
}

fn refused_session(status: i64, details: &str, text: &str, call: Call) -> Option<ApiFailure> {
    // No password was sent, so whatever a 401 says, it is the session that was refused.
    if status == 401 || text.contains("session not exist") {
        return Some(ApiFailure::new(
            ErrorKind::AccountInvalid,
            messages::SESSION_INVALID,
        ));
    }
    // The description uses 404 for a missing user and a missing folder too, so a text that names
    // one of them, or asks to wait, is not about the file.
    if text.contains("user not found") {
        return Some(in_their_words(ErrorKind::AccountInvalid, status, details));
    }
    let other = ["folder not found", "please wait"];
    let about_file = status == 404 && !other.iter().any(|phrase| text.contains(phrase));
    // Both calls ask for exactly one file, so any other 404 means that file, whatever its text.
    (about_file || text.contains("file not found")).then(|| missing_file(call, None))
}

fn missing_file(call: Call, stated: Option<u64>) -> ApiFailure {
    if call == Call::Download {
        // Two answers contradict each other; the service needs time to agree with itself.
        let kind = ErrorKind::Transient(Some(stated.unwrap_or(PAUSE)));
        return ApiFailure::new(kind, messages::DOWNLOAD_404_UNTRUSTED);
    }
    ApiFailure::new(ErrorKind::Offline, messages::FILE_OFFLINE)
}

/// What the description does not explain, sorted by the status alone; a text is shown as it is.
fn unexplained(status: i64, details: &str, call: Call, stated: Option<u64>) -> ApiFailure {
    let wait = Some(stated.unwrap_or(PAUSE));
    let (kind, message) = match status {
        429 => (ErrorKind::RateLimited(wait), Some(messages::RATE_LIMITED)),
        500..=599 => (ErrorKind::Transient(wait), Some(messages::SERVER_ERROR)),
        // The refusal may be about the password, and each new try would send it again. So a person
        // has to look at it.
        _ if call == Call::Login => (ErrorKind::AccountInvalid, None),
        _ => (ErrorKind::Transient(wait), None),
    };
    match message {
        Some(message) if details.is_empty() => ApiFailure::new(kind, message),
        _ => in_their_words(kind, status, details),
    }
}

fn in_their_words(kind: ErrorKind, status: i64, details: &str) -> ApiFailure {
    let shown = if details.is_empty() {
        "no reason given"
    } else {
        details
    };
    let mut failure = ApiFailure::new(
        kind,
        (messages::API_ERROR, &messages::api_error(status, shown)),
    );
    failure.params = vec![
        ("api_status", status.to_string()),
        ("message", shown.to_owned()),
    ];
    failure
}

/// HTTP statuses without a readable answer that we take differently from the usual.
/// `retry_after`: seconds the answer asks for.
#[must_use]
pub(crate) fn bare_http_status(
    status: u16,
    call: Call,
    retry_after: Option<u64>,
) -> Option<ApiFailure> {
    let stated = retry_after.and_then(accept);
    match (status, call) {
        (401, Call::FileInfo | Call::Download) => Some(ApiFailure::new(
            ErrorKind::AccountInvalid,
            messages::SESSION_INVALID,
        )),
        (404 | 410, Call::Download) => Some(missing_file(call, stated)),
        // The usual rule fits: the account, the address of the file, the file.
        (401, Call::Login)
        | (404 | 410, Call::FileInfo)
        | (451, Call::FileInfo | Call::Download) => None,
        // Something in front of the API refused, which is no verdict on the account. This holds the
        // whole account and then sends the password once, not once for each file. Our choice is
        // the wait of a lock, as too many sign-ins are the likeliest reason to be turned away.
        (400..=428 | 430..=499, Call::Login) => Some(ApiFailure::new(
            ErrorKind::RateLimited(Some(stated.unwrap_or(LOCK))),
            messages::LOGIN_THROTTLED,
        )),
        // The API explains itself in JSON. A refusal without it, 416 and 423 among them, says
        // nothing final about the file.
        (400..=599, _) => Some(unexplained(i64::from(status), "", call, stated)),
        _ => None,
    }
}

/// What the account says about an unexplained refusal of [`Call::Download`]: the fields
/// `is_premium` and `traffic.left` of `user/login` and `user/info`.
///
/// The description shows `null` as the traffic of a free account, so a missing number is no limit.
#[must_use]
pub(crate) fn from_account(
    is_premium: Option<bool>,
    traffic_left: Option<i64>,
) -> Option<ApiFailure> {
    // Before the traffic: waiting does not make an account premium.
    if is_premium == Some(false) {
        return Some(ApiFailure::new(
            ErrorKind::AuthRequired,
            messages::PREMIUM_REQUIRED,
        ));
    }
    // When it is refilled is not described; our choice is the wait of other daily allowances.
    traffic_left.is_some_and(|left| left <= 0).then(|| {
        ApiFailure::new(
            ErrorKind::RateLimited(Some(ALLOWANCE)),
            messages::LIMIT_REACHED,
        )
    })
}

#[cfg(test)]
#[path = "errors/tests.rs"]
mod tests;
