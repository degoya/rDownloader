//! User-facing texts and stable failure codes shared by the native and WebAssembly adapters.
//!
//! Each `(code, message)` pair exists exactly once so both targets report identical text.

/// The account has no Rapidgator password configured.
pub(crate) const PASSWORD_MISSING: (&str, &str) = (
    "rapidgator.password_missing",
    "Rapidgator password is missing",
);

/// The account asks for a second factor at the login, which the plugin has no field for.
pub(crate) const TWO_FACTOR_REQUIRED: (&str, &str) = (
    "rapidgator.two_factor_required",
    "Rapidgator asks for a two-factor code, which this plugin cannot send",
);

/// The URL is not a Rapidgator file link.
pub(crate) const UNSUPPORTED_LINK: (&str, &str) = (
    "rapidgator.unsupported_link",
    "Not a supported Rapidgator link",
);

/// Rapidgator refused the login or the password.
pub(crate) const BAD_CREDENTIALS: (&str, &str) = (
    "rapidgator.bad_credentials",
    "Rapidgator login or password is wrong",
);

/// The file does not exist (any more).
pub(crate) const FILE_OFFLINE: (&str, &str) = (
    "rapidgator.file_offline",
    "Rapidgator file is not available",
);

/// `file/download` does not find the file `file/info` has just confirmed.
pub(crate) const DOWNLOAD_404_UNTRUSTED: (&str, &str) = (
    "rapidgator.download_link_unconfirmed",
    "Rapidgator did not confirm the file is offline; retrying",
);

/// The traffic of the account is used up.
pub(crate) const LIMIT_REACHED: (&str, &str) = (
    "rapidgator.limit_reached",
    "Rapidgator traffic or storage limit was reached",
);

/// Rapidgator refuses more sign-ins for now.
pub(crate) const LOGIN_THROTTLED: (&str, &str) = (
    "rapidgator.login_throttled",
    "Rapidgator login was throttled; too many recent login attempts",
);

/// The account is not premium.
pub(crate) const PREMIUM_REQUIRED: (&str, &str) = (
    "rapidgator.premium_required",
    "Rapidgator premium account is required to use the download API",
);

/// Rapidgator does not know the session (any more).
pub(crate) const SESSION_INVALID: (&str, &str) = (
    "rapidgator.session_invalid",
    "Rapidgator reported the login session as invalid",
);

/// The API reported a fault of its own.
pub(crate) const SERVER_ERROR: (&str, &str) =
    ("rapidgator.server_error", "Rapidgator server error");

/// Bare HTTP 429 the JSON envelope didn't otherwise explain.
pub(crate) const RATE_LIMITED: (&str, &str) = (
    "rapidgator.rate_limited",
    "Rapidgator API rate limit was triggered",
);

/// The API answered with something that is not the expected JSON.
pub(crate) const INVALID_RESPONSE: (&str, &str) =
    ("rapidgator.invalid_response", "Invalid Rapidgator response");

/// `user/login` reported no error but omitted the `response.token` field.
pub(crate) const NO_TOKEN: (&str, &str) = (
    "rapidgator.no_token",
    "Rapidgator did not return a login token",
);

/// `file/download` reported no error but omitted the `response.download_url` field.
pub(crate) const NO_DOWNLOAD_URL: (&str, &str) = (
    "rapidgator.no_download_url",
    "Rapidgator did not return a download URL",
);

// --- account-less (free) website flow ---------------------------------------------------------

/// The file page carried none of the three markers the free flow needs (`var startTimerUrl`,
/// `var fid`, `var secs`); carries a `diagnosis`. Any one of
/// the three missing means the page is not a free download page this flow knows.
pub(crate) const NO_FREE_MARKERS: &str = "rapidgator.no_free_markers";

/// The free flow reached its last step but no page carried a download link; carries a
/// `diagnosis`.
pub(crate) const NO_FREE_LINK: &str = "rapidgator.no_free_link";

/// The page carried a download link on a host that does not belong to this hoster — refused
/// rather than followed. Carries the rejected `host`.
pub(crate) const FREE_LINK_HOST_MISMATCH: &str = "rapidgator.free_link_host_mismatch";

/// This IP may not start another free download yet; carries `wait_seconds` when the page stated
/// one. Covers every IP-block notice the website shows.
pub(crate) const FREE_LIMIT_REACHED: &str = "rapidgator.free_limit_reached";

/// The server-side countdown did not start (`{"state":"..."}` was not `"started"`); carries the
/// reported `state`. A temporary failure, and a very rare one.
pub(crate) const TIMER_NOT_STARTED: &str = "rapidgator.timer_not_started";

/// `AjaxGetDownloadLink` did not report `"done"`; carries the reported `state`.
pub(crate) const DOWNLOAD_LINK_NOT_READY: &str = "rapidgator.download_link_not_ready";

/// The hoster rejected the captcha answer ("Please fix the following input errors" / "The
/// verification code is incorrect").
pub(crate) const CAPTCHA_REJECTED: (&str, &str) = (
    "rapidgator.captcha_rejected",
    "Rapidgator rejected the captcha answer",
);

pub(crate) fn no_free_markers(diagnosis: &str) -> String {
    format!("Rapidgator free download page was not recognized: {diagnosis}")
}

pub(crate) fn no_free_link(diagnosis: &str) -> String {
    format!("Rapidgator free download did not yield a file link: {diagnosis}")
}

pub(crate) fn free_link_host_mismatch(host: &str) -> String {
    format!("Rapidgator returned a download link on an unexpected host: {host}")
}

pub(crate) fn free_limit_reached(seconds: Option<u64>) -> String {
    match seconds {
        Some(seconds) => format!(
            "Rapidgator free download limit reached; another download is possible in {seconds}s"
        ),
        None => "Rapidgator free download limit reached for this IP address".to_owned(),
    }
}

pub(crate) fn timer_not_started(state: &str) -> String {
    format!("Rapidgator did not start the pre-download countdown (state: {state})")
}

pub(crate) fn download_link_not_ready(state: &str) -> String {
    format!("Rapidgator did not finish the pre-download countdown (state: {state})")
}

/// The API refused in words of its own that no code here covers; carries `api_status` and
/// `message`.
pub(crate) const API_ERROR: &str = "rapidgator.api_error";

/// Unexpected HTTP status not covered by a specific code above; carries a `status` parameter.
pub(crate) const HTTP_ERROR: &str = "rapidgator.http_error";

/// A provider URL failed to parse; carries the parser `error`.
pub(crate) const INVALID_URL: &str = "rapidgator.invalid_url";

pub(crate) fn api_error(status: i64, message: &str) -> String {
    format!("Rapidgator API ({status}): {message}")
}

pub(crate) fn http_error(status: u16) -> String {
    plugin_common::messages::http_error("Rapidgator", status)
}
