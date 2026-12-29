//! User-facing texts and stable failure codes shared by the native and WebAssembly adapters.
//!
//! Each `(code, message)` pair exists exactly once so both targets report identical text.

/// The account has no Keep2Share password configured.
pub(crate) const PASSWORD_MISSING: (&str, &str) = (
    "keep2share.password_missing",
    "Keep2Share password is missing",
);

/// The URL is not a Keep2Share file link.
pub(crate) const UNSUPPORTED_LINK: (&str, &str) = (
    "keep2share.unsupported_link",
    "Not a supported Keep2Share link",
);

/// Keep2Share refused the login or the password.
pub(crate) const BAD_CREDENTIALS: (&str, &str) = (
    "keep2share.bad_credentials",
    "Keep2Share login or password is wrong",
);

/// Keep2Share asks for a captcha. The free flow answers one; the login cannot.
pub(crate) const LOGIN_CAPTCHA: (&str, &str) = (
    "keep2share.login_captcha",
    "Keep2Share requires solving a captcha",
);

/// The file is gone or blocked.
pub(crate) const FILE_OFFLINE: (&str, &str) = (
    "keep2share.file_offline",
    "Keep2Share file is not available",
);

/// The file needs a premium account.
pub(crate) const PREMIUM_REQUIRED: (&str, &str) = (
    "keep2share.premium_required",
    "Keep2Share premium account is required to download this file",
);

/// The allowed traffic is used up.
pub(crate) const TRAFFIC_EXHAUSTED: (&str, &str) = (
    "keep2share.traffic_exhausted",
    "Keep2Share traffic limit was reached",
);

/// The allowed number of downloads is used up.
pub(crate) const DOWNLOAD_LIMIT_REACHED: (&str, &str) = (
    "keep2share.download_limit_reached",
    "Keep2Share download limit was reached",
);

/// The next download has to wait.
pub(crate) const DOWNLOAD_WAIT: (&str, &str) = (
    "keep2share.download_wait",
    "Keep2Share requires waiting before this file can be downloaded",
);

/// The file is reserved for others, and premium would not help.
pub(crate) const NO_ACCESS: (&str, &str) = (
    "keep2share.no_access",
    "Keep2Share denied access to this file",
);

/// Only the owner of the file may download it.
pub(crate) const PRIVATE_FILE: (&str, &str) = (
    "keep2share.private_file",
    "Keep2Share file can only be downloaded by its owner",
);

/// Keep2Share does not accept the session. The plugin signs in once more in the same call, and
/// this is what it reports when the new token is refused as well.
pub(crate) const SESSION_INVALID: (&str, &str) = (
    "keep2share.session_invalid",
    "Keep2Share reported the auth token as invalid",
);

/// Keep2Share does not hand the file out and does not say that it is gone.
pub(crate) const FILE_NOT_READY: (&str, &str) = (
    "keep2share.file_not_ready",
    "Keep2Share cannot hand out this file right now",
);

/// Keep2Share refuses this network connection.
pub(crate) const NETWORK_RESTRICTED: (&str, &str) = (
    "keep2share.network_restricted",
    "Keep2Share denied access from this network connection",
);

/// Keep2Share asks for fewer requests, sign-ins or captchas.
pub(crate) const FLOOD: (&str, &str) = (
    "keep2share.flood",
    "Keep2Share is throttling requests from this account or IP",
);

/// Keep2Share reported a fault of its own.
pub(crate) const SERVER_ERROR: (&str, &str) =
    ("keep2share.server_error", "Keep2Share server error");

/// The API answered with something that is not the expected JSON.
pub(crate) const INVALID_RESPONSE: (&str, &str) =
    ("keep2share.invalid_response", "Invalid Keep2Share response");

/// `/login` reported no error but omitted the `auth_token` field.
pub(crate) const NO_TOKEN: (&str, &str) = (
    "keep2share.no_token",
    "Keep2Share did not return a login token",
);

/// A request body could not be serialized; carries the serializer's `error`. Never expected —
/// it replaces a panic in the guest.
pub(crate) const REQUEST_ENCODING: (&str, &str) = (
    "keep2share.request_encoding",
    "Keep2Share request could not be encoded",
);

/// `/geturl` reported no error but omitted the `url` field.
pub(crate) const NO_DOWNLOAD_URL: (&str, &str) = (
    "keep2share.no_download_url",
    "Keep2Share did not return a download URL",
);

/// The hoster rejected the captcha answer the account-less free flow submitted; [`LOGIN_CAPTCHA`]
/// is the demand for one.
pub(crate) const CAPTCHA_REJECTED: (&str, &str) = (
    "keep2share.captcha_rejected",
    "Keep2Share rejected the captcha answer",
);

/// `POST /requestcaptcha` answered without a usable `challenge`/`captcha_url` pair, or the
/// image URL did not serve an image at all — a defect of the flow, not of the link.
pub(crate) const CAPTCHA_UNAVAILABLE: (&str, &str) = (
    "keep2share.captcha_unavailable",
    "Keep2Share did not return a solvable captcha challenge",
);

/// The account-less free flow hit a download-count/traffic/wait limit that no captcha and no
/// countdown can work around (a stated limit, or a `time_wait` above
/// 180 seconds): without an account that is an IP block, so this is reported as
/// `IpBlocked` and the scheduler holds back every other free Keep2Share link instead of
/// burning a wait and a paid captcha on each of them. Carries `wait_seconds` when the API
/// stated one, plus the provider `message`.
pub(crate) const FREE_LIMIT_REACHED: &str = "keep2share.free_limit_reached";

/// The free flow ran to its end but `/geturl` never returned a `url`; carries a `diagnosis`
/// (the API's own `message`, when it sent one).
pub(crate) const NO_FREE_LINK: &str = "keep2share.no_free_link";

/// The API refused in words of its own that no code here covers; carries `api_status` and
/// `message`.
pub(crate) const API_ERROR: &str = "keep2share.api_error";

/// Unexpected HTTP status not covered by a specific code above; carries a `status` parameter.
pub(crate) const HTTP_ERROR: &str = "keep2share.http_error";

/// A provider URL failed to parse; carries the parser `error`.
pub(crate) const INVALID_URL: &str = "keep2share.invalid_url";

pub(crate) fn free_limit_reached(seconds: Option<u64>) -> String {
    match seconds {
        Some(seconds) => format!(
            "Keep2Share free download limit reached; another download is possible in {seconds}s"
        ),
        None => "Keep2Share free download limit reached for this IP address".to_owned(),
    }
}

pub(crate) fn no_free_link(diagnosis: &str) -> String {
    format!("Keep2Share free download did not yield a file link: {diagnosis}")
}

pub(crate) fn api_error(status: i64, message: &str) -> String {
    format!("Keep2Share API ({status}): {message}")
}

pub(crate) fn http_error(status: u16) -> String {
    plugin_common::messages::http_error("Keep2Share", status)
}
