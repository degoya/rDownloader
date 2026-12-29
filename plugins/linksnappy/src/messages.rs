//! User-facing texts and stable failure codes shared by the native and WebAssembly adapters.
//!
//! Each `(code, message)` pair exists exactly once so both targets report identical text.

/// The account has no LinkSnappy password configured.
pub(crate) const PASSWORD_MISSING: (&str, &str) = (
    "linksnappy.password_missing",
    "LinkSnappy password is missing",
);

/// The request carried no account identity.
pub(crate) const ACCOUNT_MISSING: (&str, &str) = (
    "linksnappy.account_missing",
    "LinkSnappy account is missing",
);

/// `link.check_unsupported`, reproduced verbatim from the native `Resolver` trait's default
/// `check()` (`rd_plugin_api::Resolver::check`) — LinkSnappy has no batch link-status endpoint
/// (availability is only checked one link at a time via the same `linkgen` call `resolve()` uses),
/// so `check()` is left at the trait default on the native side. The WIT `Guest` trait has no such
/// default (every export must be implemented), so `guest.rs` reproduces it explicitly via this
/// constant instead of a hand-copied literal that could drift.
/// `native/tests.rs::check_defaults_to_unsupported` asserts the native adapter's (trait-default)
/// output equals this constant.
pub(crate) const CHECK_UNSUPPORTED: (&str, &str) = (
    "link.check_unsupported",
    "Link check is not supported by this resolver",
);

/// LinkSnappy refused the username or the password.
pub(crate) const BAD_CREDENTIALS: (&str, &str) = (
    "linksnappy.bad_credentials",
    "LinkSnappy username or password is wrong",
);

/// The account has to be confirmed through the e-mail LinkSnappy sent.
pub(crate) const TWO_FACTOR_REQUIRED: (&str, &str) = (
    "linksnappy.two_factor_required",
    "LinkSnappy requires confirming this login via the e-mail sent to the account",
);

/// LinkSnappy has no server for this file host at the moment.
pub(crate) const HOST_UNAVAILABLE: (&str, &str) = (
    "linksnappy.host_unavailable",
    "LinkSnappy has no server available for this file host right now",
);

/// Too many links were asked for in a short time; [`LIMIT_REACHED`] is the quota.
pub(crate) const TOO_MANY_REQUESTS: (&str, &str) = (
    "linksnappy.too_many_requests",
    "LinkSnappy rejected the request; too many recent download requests",
);

/// The traffic or the number of downloads of the account is used up.
pub(crate) const LIMIT_REACHED: (&str, &str) = (
    "linksnappy.limit_reached",
    "LinkSnappy traffic or download limit was reached",
);

/// LinkSnappy does not understand this link.
pub(crate) const INVALID_LINK_FORMAT: (&str, &str) = (
    "linksnappy.invalid_link_format",
    "LinkSnappy does not recognize this link's format",
);

/// The file is gone from its host.
pub(crate) const FILE_OFFLINE: (&str, &str) = (
    "linksnappy.file_offline",
    "LinkSnappy file is not available",
);

/// The membership has run out.
pub(crate) const ACCOUNT_EXPIRED: (&str, &str) = (
    "linksnappy.account_expired",
    "LinkSnappy account has expired",
);

/// The file asks for a password, which a request cannot carry (`ResolveRequest` has only a URL).
pub(crate) const PASSWORD_PROTECTED: (&str, &str) = (
    "linksnappy.password_protected",
    "LinkSnappy file requires a download password, which this plugin cannot supply",
);

/// The account needs an Elite membership.
pub(crate) const PREMIUM_REQUIRED: (&str, &str) = (
    "linksnappy.premium_required",
    "LinkSnappy Elite (premium) membership is required to use the download API",
);

/// LinkSnappy does not serve this file host.
pub(crate) const HOST_UNSUPPORTED: (&str, &str) = (
    "linksnappy.host_unsupported",
    "LinkSnappy does not support this file host",
);

/// `genLinks` reported no error but omitted `links` entirely, or the one `links[0]` entry it did
/// return omitted `generated` — both root causes are one temporary condition ("Failed to find
/// final downloadurl") with no explicit wait (default scheduler backoff), hence `Transient` here
/// rather than the `Permanent` other multihoster plugins in this workspace use for a missing
/// download URL.
pub(crate) const NO_DOWNLOAD_URL: (&str, &str) = (
    "linksnappy.no_download_url",
    "LinkSnappy did not return a download URL",
);

/// HTTP 429, not covered by a JSON error envelope.
pub(crate) const RATE_LIMITED: (&str, &str) = (
    "linksnappy.rate_limited",
    "LinkSnappy API rate limit was triggered",
);

/// HTTP 5xx, or a bare HTTP 425, not covered by a JSON error envelope.
pub(crate) const SERVER_ERROR: (&str, &str) =
    ("linksnappy.server_error", "LinkSnappy server error");

/// The API answered with something that is not the expected JSON.
pub(crate) const INVALID_RESPONSE: (&str, &str) =
    ("linksnappy.invalid_response", "Invalid LinkSnappy response");

/// The API refused in words of its own that no code here covers; carries the provider `message`.
pub(crate) const API_ERROR: &str = "linksnappy.api_error";

/// Unexpected HTTP status not covered by a specific code above; carries a `status` parameter.
pub(crate) const HTTP_ERROR: &str = "linksnappy.http_error";

/// A provider URL failed to parse; carries the parser `error`.
pub(crate) const INVALID_URL: &str = "linksnappy.invalid_url";

pub(crate) fn api_error(message: &str) -> String {
    format!("LinkSnappy API error: {message}")
}

pub(crate) fn http_error(status: u16) -> String {
    plugin_common::messages::http_error("LinkSnappy", status)
}
