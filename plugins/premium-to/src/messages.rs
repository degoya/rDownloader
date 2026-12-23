//! User-facing texts and stable failure codes.
//!
//! Each `(code, message)` pair exists exactly once, and `locales/{de,en,es,fr}.json` translate
//! exactly these codes. The service's own `message` appears in none of them: the `code` beside
//! it is what the description documents.

/// The account has no API key stored.
pub(crate) const API_KEY_MISSING: (&str, &str) = (
    "premiumto.api_key_missing",
    "This Premium.to account has no API key yet",
);

/// The request carried no account identity.
pub(crate) const ACCOUNT_MISSING: (&str, &str) =
    ("premiumto.account_missing", "Premium.to account is missing");

/// The core's own code: the API has no method that asks about a link without fetching it.
pub(crate) const CHECK_UNSUPPORTED: (&str, &str) = (
    "link.check_unsupported",
    "Link check is not supported by this resolver",
);

/// `400`, "Invalid parameters".
pub(crate) const INVALID_REQUEST: (&str, &str) = (
    "premiumto.invalid_request",
    "Premium.to rejected the request as invalid",
);

/// `401`, "Invalid API authentication".
pub(crate) const BAD_CREDENTIALS: (&str, &str) = (
    "premiumto.bad_credentials",
    "The Premium.to user ID or API key is wrong",
);

/// `402`, "Filehost is not supported".
pub(crate) const HOST_UNSUPPORTED: (&str, &str) = (
    "premiumto.host_unsupported",
    "Premium.to does not support this file host",
);

/// `403`, "Not enough traffic". The suffix is the core's: the account waits for its traffic
/// (`rd_core::is_account_traffic_exhausted`), not only this one hoster.
pub(crate) const TRAFFIC_EXHAUSTED: (&str, &str) = (
    "premiumto.traffic_exhausted",
    "The Premium.to account has not enough traffic left",
);

/// `404`, "File not found".
pub(crate) const FILE_OFFLINE: (&str, &str) = (
    "premiumto.file_offline",
    "Premium.to reports that the file is not available",
);

/// `429`, "Too many open connections".
pub(crate) const TOO_MANY_CONNECTIONS: (&str, &str) = (
    "premiumto.too_many_connections",
    "Premium.to reports too many open connections on this account",
);

/// `500`, "Currently no available premium acccount for this filehost". The suffix is the core's:
/// only the pair of this account and the link's hoster waits (`rd_core::is_host_hold`).
pub(crate) const HOST_UNAVAILABLE: (&str, &str) = (
    "premiumto.host_unavailable",
    "Premium.to has no premium account available for this file host right now",
);

/// An HTTP `429` with no document that says more.
pub(crate) const RATE_LIMITED: (&str, &str) = (
    "premiumto.rate_limited",
    "The Premium.to request limit was reached",
);

/// An HTTP `5xx` with no document that says more.
pub(crate) const SERVER_ERROR: (&str, &str) = ("premiumto.server_error", "Premium.to server error");

/// The answer is not the documented JSON.
pub(crate) const INVALID_RESPONSE: (&str, &str) =
    ("premiumto.invalid_response", "Invalid Premium.to response");

/// A `code` the description does not name; carries it as `api_code`.
pub(crate) const API_ERROR: &str = "premiumto.api_error";

/// An HTTP status not covered above; carries `status`.
pub(crate) const HTTP_ERROR: &str = "premiumto.http_error";

pub(crate) fn api_error(code: i64) -> String {
    format!("Premium.to API error {code}")
}

pub(crate) fn http_error(status: u16) -> String {
    plugin_common::messages::http_error("Premium.to", status)
}
