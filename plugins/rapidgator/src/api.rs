//! Target-independent Rapidgator API v2 logic: URL matching, request/response shapes and error
//! classification. Shared verbatim by the native (`native.rs`) and WebAssembly (`guest.rs`)
//! adapters so both report byte-identical failure codes and messages; neither `rd-core` nor
//! `wit-bindgen`'s generated types are used here, only `serde`/`serde_json`/`url`, which are
//! available on every target.
//!
//! IMPL-VERIFY summary (the known handling of Rapidgator's API v2): endpoints/params
//! (`user/login?login=&password=`, `file/info?token=&file_id=`, `file/download?token=&file_id=`)
//! and the `{"response": T|null, "status": <int>, "details": "..."}` envelope shape are confirmed
//! verbatim. `check_account` skips a separate `user/info` call — that endpoint only validates a
//! *cached* session, which this plugin never has (`user/login`'s own response already carries
//! `user`/`storage`). [`classify_status`]/[`ensure_http_status`]'s doc comments carry the full
//! per-branch enumeration and retry-delay provenance; the exhaustive walk-through of every error
//! arm this implements lives in `api/tests.rs`'s module doc, next to the tests that assert each
//! one.

use plugin_common::address::Parts;
use plugin_common::failure::{ApiFailure, ErrorKind, HttpError, HttpWords};
use plugin_common::label::civil_date;
use serde::Deserialize;

use crate::messages;

/// Bare hostnames (no `www.` prefix) this hoster's file links carry.
pub(crate) const MATCH_HOSTS: &[&str] = &["rapidgator.net", "rg.to", "rapidgator.asia"];

pub(crate) const API_BASE: &str = "https://rapidgator.net/api/v2";

/// Extracts the file id from a Rapidgator link, e.g. `https://rapidgator.net/file/<id>` or
/// `https://rapidgator.net/file/<id>/name.html`.
///
/// Matches `(?i)/file/([a-z0-9]{32}|\d+)` — the host (`www.`-stripped) must be one
/// of [`MATCH_HOSTS`], the path must start with `/file/`, and the id is the first path segment
/// after it, accepted only if it is exactly 32 ASCII alphanumeric characters or one-or-more ASCII
/// digits (`[a-z0-9]{32}` is case-insensitive, so any letter, not just hex digits).
///
/// Read from [`Parts`] (RD-1560-27): credentials, a `\` or a dot segment refuse the link rather
/// than being mapped onto the provider's host or another path.
pub(crate) fn file_id<'a>(url: &Parts<'a>) -> Option<&'a str> {
    if !url.is_http() || url.credentials || !MATCH_HOSTS.contains(&url.site().as_str()) {
        return None;
    }
    url.segments()?;
    let rest = url.path.strip_prefix("/file/")?;
    let segment = rest.split('/').next().unwrap_or("");
    let is_32_char_id = segment.len() == 32 && segment.chars().all(|c| c.is_ascii_alphanumeric());
    let is_numeric_id = !segment.is_empty() && segment.chars().all(|c| c.is_ascii_digit());
    (is_32_char_id || is_numeric_id).then_some(segment)
}

/// Validates the raw download URL string `file/download`'s `response.download_url` carries.
/// Shared so a malformed URL from the API produces the exact same `rapidgator.invalid_url`
/// failure on both the native and guest adapters instead of one erroring and the other silently
/// forwarding a URL that later fails to parse deeper in the pipeline (or not at all, on the guest
/// side, where `ResolvedDownload.url` is a bare `String`).
pub(crate) fn parse_download_url(raw: &str) -> Result<String, ApiFailure> {
    plugin_common::failure::download_address(messages::INVALID_URL, raw)
}

/// Generic `{"response": T|null, "status": <int>, "details": "..."}` envelope every Rapidgator
/// v2 endpoint answers with (see the module-level IMPL-VERIFY note on classification).
#[derive(Deserialize)]
pub(crate) struct Envelope<T> {
    pub(crate) response: Option<T>,
    pub(crate) status: Option<i64>,
    pub(crate) details: Option<String>,
}

/// `response` of `GET user/login`.
#[derive(Deserialize)]
pub(crate) struct LoginResult {
    pub(crate) token: Option<String>,
    pub(crate) user: Option<UserInfo>,
}

#[derive(Deserialize)]
pub(crate) struct UserInfo {
    pub(crate) is_premium: Option<bool>,
    pub(crate) premium_end_time: Option<i64>,
    #[serde(default)]
    pub(crate) traffic: Option<Traffic>,
}

#[derive(Deserialize)]
pub(crate) struct Traffic {
    pub(crate) left: Option<i64>,
}

/// `response` of `GET file/info`.
#[derive(Deserialize)]
pub(crate) struct FileInfoResult {
    pub(crate) file: Option<FileEntry>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct FileEntry {
    pub(crate) name: Option<String>,
    pub(crate) size: Option<i64>,
}

/// `response` of `GET file/download`.
#[derive(Deserialize)]
pub(crate) struct DownloadResult {
    pub(crate) download_url: Option<String>,
}

/// The subscription end the account label states, from `user/login`'s `response.user`
/// fields: the civil date of `premium_end_time`, and only while the account is premium.
pub(crate) fn premium_until(premium: bool, premium_end_time: Option<i64>) -> Option<String> {
    premium_end_time.filter(|_| premium).map(civil_date)
}

/// Classifies a non-success `status`/`details` pair from the envelope, in the known precedence
/// order (see `api/tests.rs`'s module doc for the full per-branch enumeration this implements,
/// with retry-delay provenance).
///
/// `trust_404`: `file/info` passes `true` (a 404 there is trusted unconditionally as "file
/// offline"); `file/download` passes `false`, because a 404 on that endpoint is explicitly *not*
/// trusted — the known note: "Rapidgator API IN SOME SITUATIONS has a bug which will return invalid
/// offline status. Do NOT trust this status anymore!" (this is an API-bug workaround, unrelated to
/// session caching). An untrusted 404 is retried instead of declared offline.
fn classify_status(status: i64, message: &str, trust_404: bool) -> ApiFailure {
    let lower = message.to_ascii_lowercase();
    if status == 423 || lower.contains("exceeded traffic") {
        return ApiFailure::new(ErrorKind::RateLimited(Some(300)), messages::LIMIT_REACHED);
    }
    if message.contains("Denied by IP") {
        return ApiFailure::new(ErrorKind::RateLimited(Some(7200)), messages::IP_DENIED);
    }
    if message.contains("Please wait") {
        return ApiFailure::new(ErrorKind::RateLimited(Some(300)), messages::LOGIN_THROTTLED);
    }
    if message.contains("User is not PREMIUM")
        || message.contains("This file can be downloaded by premium only")
        || message.contains("You can download files up to")
    {
        return ApiFailure::new(ErrorKind::AuthRequired, messages::PREMIUM_REQUIRED);
    }
    if message.contains("Login or password is wrong")
        || message.contains("Error: Error e-mail or password")
        || message.contains("Password cannot be blank")
        || message.contains("User is FROZEN")
        || lower
            .contains("error: account locked for violation of our terms. please contact support.")
        || message.contains("Parameter login or password is missing")
        || (status == 401 && lower.contains("wrong e-mail or password"))
    {
        return ApiFailure::new(ErrorKind::AccountInvalid, messages::BAD_CREDENTIALS);
    }
    if status == 401
        || lower.contains("session not exist")
        || lower.contains("session doesn't exist")
    {
        return ApiFailure::new(ErrorKind::Transient(None), messages::SESSION_INVALID);
    }
    match status {
        404 if trust_404 => ApiFailure::new(ErrorKind::Offline, messages::FILE_OFFLINE),
        404 => ApiFailure::new(
            ErrorKind::Transient(Some(60)),
            messages::DOWNLOAD_404_UNTRUSTED,
        ),
        500 => ApiFailure::new(ErrorKind::Transient(Some(300)), messages::SERVER_ERROR),
        503 => ApiFailure::new(ErrorKind::Transient(Some(1800)), messages::SERVER_ERROR),
        _ if lower.contains("this download session is not for you")
            || lower.contains("session not found") =>
        {
            ApiFailure::new(ErrorKind::Transient(None), messages::SESSION_INVALID)
        }
        // A temporary block of 60 seconds — the same kind as "Denied by IP"/traffic-limit
        // above, so `RateLimited` rather than
        // `AccountInvalid` (see `messages::IP_CONFIRMATION_REQUIRED`'s doc comment).
        _ if message
            .contains("Error: You requested login to your account from unusual Ip address") =>
        {
            ApiFailure::new(
                ErrorKind::RateLimited(Some(60)),
                messages::IP_CONFIRMATION_REQUIRED,
            )
        }
        _ => {
            // An unrecognized error is retryable (60s), not permanent.
            let text = messages::api_error(status, message);
            ApiFailure::new(
                ErrorKind::Transient(Some(60)),
                (messages::API_ERROR, text.as_str()),
            )
            .with_param("api_status", status.to_string())
            .with_param("message", message)
        }
    }
}

/// Checks an envelope's `status`/`details` pair; `None` for success (`status` absent or `200`).
/// `trust_404` — see [`classify_status`].
pub(crate) fn error_from_envelope(
    status: Option<i64>,
    details: Option<&str>,
    trust_404: bool,
) -> Option<ApiFailure> {
    let status = match status {
        None | Some(200) => return None,
        Some(value) => value,
    };
    Some(classify_status(
        status,
        details.unwrap_or("Unknown Rapidgator API error"),
        trust_404,
    ))
}

/// Maps a bare HTTP status whose body did not parse as an [`Envelope`] (the status checks run
/// before any JSON parsing is attempted). `trust_404` — see [`classify_status`]; the same
/// distinction applies here too.
///
/// Rapidgator's own statuses come first — an untrusted 404, 416, 423 and the long waits
/// known for 500 and 503 — and everything else goes through the mapping every plugin shares
/// (`plugin_common::http_status`, RD-191-07): 403 is a refused account like 401, a trusted 404
/// and a 410 are final (`Permanent`, owner 2026-10-04), a 451 is `Offline` and retried, and a
/// 429 carries the `Retry-After` it stated. A stated wait also replaces the fixed one on a 500
/// or 503.
pub(crate) fn ensure_http_status(
    status: u16,
    trust_404: bool,
    retry_after: Option<u64>,
) -> Result<(), ApiFailure> {
    use plugin_common::HttpRefusal;
    let wait = plugin_common::http_status(status, retry_after)
        .err()
        .and_then(|refusal| match refusal {
            HttpRefusal::RateLimited(wait) | HttpRefusal::ServerError(wait) => wait,
            _ => None,
        });
    match status {
        404 if !trust_404 => {
            return Err(ApiFailure::new(
                ErrorKind::Transient(Some(60)),
                messages::DOWNLOAD_404_UNTRUSTED,
            ));
        }
        416 => {
            return Err(ApiFailure::new(
                ErrorKind::Transient(Some(300)),
                messages::SERVER_ERROR,
            ));
        }
        423 => {
            return Err(ApiFailure::new(
                ErrorKind::RateLimited(Some(300)),
                messages::LIMIT_REACHED,
            ));
        }
        500 => {
            return Err(ApiFailure::new(
                ErrorKind::Transient(wait.or(Some(3600))),
                messages::SERVER_ERROR,
            ));
        }
        503 => {
            return Err(ApiFailure::new(
                ErrorKind::Transient(wait.or(Some(300))),
                messages::SERVER_ERROR,
            ));
        }
        _ => {}
    }
    HTTP.ensure_http_status(status, retry_after)
}

/// How Rapidgator's codes name every status class [`ensure_http_status`] leaves to the shared
/// mapping; a 429 and a 5xx carry the wait they stated.
///
/// Without a stated wait a `429` waits a minute and a `5xx` five minutes: the fallback the
/// API plugins share (RD-1120-10).
pub(crate) const HTTP: HttpWords = HttpWords {
    unauthorized: messages::BAD_CREDENTIALS,
    gone: messages::FILE_OFFLINE,
    unavailable: messages::FILE_OFFLINE,
    rate_limited: messages::RATE_LIMITED,
    server_error: messages::SERVER_ERROR,
    rate_limited_wait: Some(60),
    server_error_wait: Some(300),
    other: HttpError {
        code: messages::HTTP_ERROR,
        text: messages::http_error,
    },
};

#[cfg(test)]
#[path = "api/tests.rs"]
mod tests;
