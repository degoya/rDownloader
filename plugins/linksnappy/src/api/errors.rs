// Single facts, named below, come from JDownloader's source,
// jd/plugins/hoster/LinkSnappyCom.java (GPL-3.0-or-later); no code of it (NOTICE).

//! What an error of the `LinkSnappy` API means for the queue.
//!
//! Written from: the provider's FAQ (<https://linksnappy.com/faqs>) and terms
//! (<https://linksnappy.com/tos>), read on 2026-12-28. There is no public API description; we know
//! the server texts only through the source code of `JDownloader` (GPLv3) and use the bare texts, no
//! code. "not supported" does not come from there: it is our own assumption, without evidence. What
//! each text leads to is our decision, made from its wording.

use serde_json::Value;

use crate::messages;
use plugin_common::FailureKind as ErrorKind;
use plugin_common::failure::ApiFailure;
use plugin_common::page_text::single_spaced;
use plugin_common::waits::{ALLOWANCE, PAUSE, accept, duration_after};

type Message = (&'static str, &'static str);

/// About the account, whatever was asked for.
///
/// Limits stand first: a text that also advertises the membership must not disable an account that
/// works again after the reset. "Expired" stands before the membership, being the exact reason.
const ACCOUNT: &[(&str, ErrorKind, Message)] = &[
    // The FAQ names 00:00 UTC for "the download quota"; that both texts mean it is our reading.
    (
        "account has exceeded the daily quota",
        ErrorKind::RateLimited(Some(ALLOWANCE)),
        messages::LIMIT_REACHED,
    ),
    (
        "you have reached max download limit of",
        ErrorKind::RateLimited(Some(ALLOWANCE)),
        messages::LIMIT_REACHED,
    ),
    // Too many requests, not too much data. The terms only speak of temporary limits: our choice.
    (
        "you have reached max download request",
        ErrorKind::RateLimited(Some(PAUSE)),
        messages::TOO_MANY_REQUESTS,
    ),
    // Only the person can put these right.
    (
        "your account has expired",
        ErrorKind::AccountInvalid,
        messages::ACCOUNT_EXPIRED,
    ),
    (
        "please upgrade to elite membership",
        ErrorKind::AuthRequired,
        messages::PREMIUM_REQUIRED,
    ),
    (
        "incorrect username or password",
        ErrorKind::AccountInvalid,
        messages::BAD_CREDENTIALS,
    ),
    (
        "two-factor verification required",
        ErrorKind::AccountInvalid,
        messages::TWO_FACTOR_REQUIRED,
    ),
];

/// About a link; without one these texts cannot mean what they say.
///
/// "not supported" stands last: it is so short that it may be part of a more exact text.
const LINK: &[(&str, ErrorKind, Message)] = &[
    (
        "file deleted on",
        ErrorKind::Offline,
        messages::FILE_OFFLINE,
    ),
    ("file not found", ErrorKind::Offline, messages::FILE_OFFLINE),
    (
        "this file requires password",
        ErrorKind::Permanent,
        messages::PASSWORD_PROTECTED,
    ),
    // The FAQ calls outages of a host temporary and usually short, without a time: our choice.
    (
        "no server available for this filehost",
        ErrorKind::Transient(Some(PAUSE)),
        messages::HOST_UNAVAILABLE,
    ),
    (
        "invalid file url format",
        ErrorKind::Unsupported,
        messages::INVALID_LINK_FORMAT,
    ),
    (
        "not supported",
        ErrorKind::Unsupported,
        messages::HOST_UNSUPPORTED,
    ),
];

/// Sorts an error text; `has_link`: the request was about a link, not about the account.
#[must_use]
pub(crate) fn classify_message(message: &str, has_link: bool) -> ApiFailure {
    let text = single_spaced(&message.to_lowercase());
    let link_rows = if has_link { LINK } else { &[] };
    let known = ACCOUNT
        .iter()
        .chain(link_rows)
        .find(|(phrase, ..)| text.contains(phrase));
    let Some((_, kind, own_message)) = known else {
        return unknown(message.trim());
    };
    let mut failure = ApiFailure::new(kind.clone(), *own_message);
    // Only here can a time in the text be the wait; beside a quota it would describe the quota.
    let stated = ["again in", "wait"]
        .into_iter()
        .filter_map(|word| duration_after(&text, word));
    if *own_message == messages::TOO_MANY_REQUESTS
        && let Some(seconds) = stated.max()
    {
        failure.kind = ErrorKind::RateLimited(Some(seconds));
    }
    failure
}

/// Tried again at the queue's own pace: giving up on a text nobody has read yet costs the file.
fn unknown(message: &str) -> ApiFailure {
    let kind = ErrorKind::Transient(None);
    let mut failure = ApiFailure::new(kind, (messages::API_ERROR, &messages::api_error(message)));
    failure.params.push(("message", message.to_owned()));
    failure
}

/// The error text of an answer, or `None` if the answer reports success.
#[must_use]
pub(crate) fn error_message(status: Option<&str>, error: Option<&Value>) -> Option<String> {
    let status = status.map(str::trim).filter(|status| !status.is_empty());
    if status.is_some_and(|status| status.eq_ignore_ascii_case("ok")) {
        return None;
    }
    let mut parts = Vec::new();
    if let Some(error) = error {
        collect_text(error, &mut parts);
    }
    if parts.is_empty() {
        return status.map(|status| format!("no reason given (status {status})"));
    }
    Some(parts.join("; "))
}

/// Every text and number in `value`, however deep. `null`, `false` and "" say that nothing is
/// wrong, and `true` does not say what is.
fn collect_text(value: &Value, parts: &mut Vec<String>) {
    match value {
        Value::Null | Value::Bool(_) => {}
        Value::Number(number) => parts.push(number.to_string()),
        Value::String(text) if text.trim().is_empty() => {}
        Value::String(text) => parts.push(text.trim().to_owned()),
        Value::Array(items) => items.iter().for_each(|item| collect_text(item, parts)),
        Value::Object(fields) => fields.values().for_each(|field| collect_text(field, parts)),
    }
}

/// HTTP statuses without a readable answer that we take differently from the usual.
/// `retry_after`: seconds the answer asks for.
///
/// 425 is "Too Early" (RFC 8470): the request may succeed later, so it must not end the file. That
/// `LinkSnappy` sends it while it prepares a file is our assumption. It concerns one file, not the
/// account. The wait is our choice: how long preparing takes is unknown, and with short waits the
/// tries would be used up, and the file lost, within minutes.
#[must_use]
pub(crate) fn bare_http_status(status: u16, retry_after: Option<u64>) -> Option<ApiFailure> {
    let seconds = retry_after.and_then(accept).unwrap_or(PAUSE);
    (status == 425)
        .then(|| ApiFailure::new(ErrorKind::Transient(Some(seconds)), messages::SERVER_ERROR))
}

#[cfg(test)]
#[path = "errors/tests.rs"]
mod tests;
