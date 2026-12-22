//! User-facing texts and stable failure codes shared by the native and WebAssembly adapters.
//!
//! Each `(code, message)` pair exists exactly once so both targets report identical text.

/// The account has no premium.to API key configured.
pub(crate) const API_KEY_MISSING: (&str, &str) =
    ("premiumto.api_key_missing", "premium.to API key is missing");

/// The request carried no account identity.
pub(crate) const ACCOUNT_MISSING: (&str, &str) =
    ("premiumto.account_missing", "premium.to account is missing");

/// The API answered `{"code":401,"message":"Invalid API authentication"}`: the user id or the
/// API key is wrong, or the key was regenerated on the website.
pub(crate) const AUTH_INVALID: (&str, &str) = (
    "premiumto.auth_invalid",
    "premium.to API credentials are invalid",
);

/// The API answered `{"code":400,"message":"Invalid parameters"}`.
pub(crate) const INVALID_PARAMETERS: (&str, &str) = (
    "premiumto.invalid_parameters",
    "premium.to rejected the request parameters",
);

/// The API answered `{"code":402,"message":"Filehost is not supported"}`. The host is not in the
/// account's enabled catalogue, so this account cannot serve it.
pub(crate) const HOST_UNSUPPORTED: (&str, &str) = (
    "premiumto.host_unsupported",
    "premium.to does not serve this file host",
);

/// The API answered `{"code":403,"message":"Not enough traffic"}` or the traffic check found
/// nothing left. The code ends in `.traffic_exhausted`, which tells the scheduler to pause the
/// account's other files and check it again later.
pub(crate) const TRAFFIC_EXHAUSTED: (&str, &str) = (
    "premiumto.traffic_exhausted",
    "premium.to account traffic is used up",
);

/// How long a spent traffic balance is reported as a wait, in seconds. The balance only changes
/// when the account buys or receives traffic, or an old charge rolls out of its window; the
/// scheduler rechecks the account on its own interval before this elapses.
pub(crate) const TRAFFIC_EXHAUSTED_WAIT_SECONDS: u64 = 60 * 60;

/// The API answered `{"code":404,"message":"File not found"}`.
pub(crate) const FILE_OFFLINE: (&str, &str) =
    ("premiumto.file_offline", "premium.to file is not available");

/// The API answered `{"code":429,"message":"Too many open connections"}`.
pub(crate) const TOO_MANY_CONNECTIONS: (&str, &str) = (
    "premiumto.too_many_connections",
    "premium.to rejected the request; too many open connections",
);

/// The API answered `{"code":500,"message":"Currently no available premium acccount for this
/// filehost"}`. The code ends in `.host_unavailable`, a per-host hold: the account's other
/// hosters keep working.
pub(crate) const HOST_UNAVAILABLE: (&str, &str) = (
    "premiumto.host_unavailable",
    "premium.to currently has no premium account available for this file host",
);

/// The link passed to `resolve()` is not an http(s) address premium.to could fetch.
pub(crate) const INVALID_LINK: (&str, &str) = (
    "premiumto.invalid_link",
    "premium.to can only download http(s) links",
);

/// HTTP 429, not covered by the JSON API's own code.
pub(crate) const RATE_LIMITED: (&str, &str) = (
    "premiumto.rate_limited",
    "premium.to API rate limit was triggered",
);

/// HTTP 5xx.
pub(crate) const SERVER_ERROR: (&str, &str) = ("premiumto.server_error", "premium.to server error");

/// The API answered with something that is not the expected JSON.
pub(crate) const INVALID_RESPONSE: (&str, &str) =
    ("premiumto.invalid_response", "Invalid premium.to response");

/// The API reported a code not covered by a specific message above; carries the provider's
/// numeric `api_code` and its `message`.
pub(crate) const API_ERROR: &str = "premiumto.api_error";

/// Unexpected HTTP status not covered by a specific code above; carries a `status` parameter.
pub(crate) const HTTP_ERROR: &str = "premiumto.http_error";

pub(crate) fn api_error(message: &str) -> String {
    format!("premium.to API error: {message}")
}

pub(crate) fn http_error(status: u16) -> String {
    plugin_common::messages::http_error("premium.to", status)
}
