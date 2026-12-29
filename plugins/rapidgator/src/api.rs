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
//! session, and `user/login`'s own response already carries `user`/`storage`; the host gives an
//! account check a login answer at most five minutes old.
//!
//! What a refusal means is decided in `api/errors.rs`.
//!
//! Read for the behaviour, the refusals excepted: JDownloader, `RapidGatorNet.java`
//! (GPL-3.0-or-later).

use plugin_common::address::Parts;
use plugin_common::failure::{ApiFailure, HttpError, HttpWords};
use plugin_common::label::civil_date;
use serde::Deserialize;

use crate::messages;

mod errors;

pub(crate) use errors::{Call, error_from_envelope, from_account};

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
/// v2 endpoint answers with.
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

/// `response` of `GET user/info`: the same `user` a login carries, as it is now.
#[derive(Deserialize)]
pub(crate) struct AccountResult {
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

/// The refusal in a bare HTTP status, whose body is no [`Envelope`]: what `api/errors.rs` says
/// about it, else the mapping every plugin shares (RD-191-07).
pub(crate) fn ensure_http_status(
    status: u16,
    call: Call,
    retry_after: Option<u64>,
) -> Result<(), ApiFailure> {
    match errors::bare_http_status(status, call, retry_after) {
        Some(failure) => Err(failure),
        None => HTTP.ensure_http_status(status, retry_after),
    }
}

/// How Rapidgator's codes name every status class of the shared mapping; a 429 and a 5xx carry
/// the wait they stated.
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
