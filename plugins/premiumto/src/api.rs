//! Target-independent premium.to API logic: request shapes, response reading and error
//! classification. Shared verbatim by the native (`native.rs`) and WebAssembly (`guest.rs`)
//! adapters so both report identical failure codes and messages; neither `rd-core` nor
//! `wit-bindgen`'s generated types are used here, only `serde`/`serde_json` and
//! `plugin-common`, which are available on every target.
//!
//! API notes (premium.to/API.html, checked against the live endpoints):
//!
//! - Every call takes `userid` and `apikey` as query parameters. The documentation's `http://`
//!   addresses answer on `https://` as well, and the plugin uses HTTPS only: the same query
//!   carries the API key, and the transfer engine attaches it over TLS only.
//! - `traffic.php` answers `{"code":200,"traffic":<bytes>,"specialtraffic":<bytes>}`. Both
//!   figures are byte counts; the remaining traffic is their sum, as JDownloader and pyLoad
//!   both report it.
//! - `hosts.php` answers `{"code":200,"hosts":["rapidgator.net", ...]}` with the hosters the
//!   account has enabled in its DLM menu.
//! - `getfile.php?link=<url-encoded hoster URL>` is the download endpoint itself: it answers
//!   with the file's bytes, a `302` to another server, or an HTTP `200` JSON error document.
//!   The resolver never calls it — the transfer engine fetches it with the account's query
//!   credential attached. Its JSON errors are listed in [`classify`] so the same mapping serves
//!   every endpoint that does answer with JSON.
//! - Errors always come as `{"code":<number>,"message":"<text>"}` with HTTP status `200`.

use plugin_common::address::Parts;
use plugin_common::failure::{ApiFailure, ErrorKind, HttpError, HttpWords};
use plugin_common::percent_encode;
use serde::Deserialize;

use crate::messages;

/// `premiumto_api_key` in the manifest: the secret slot holding the API key from the account's
/// "Account" page. The user id is the account's user name and travels as `{{username}}`.
pub(crate) const API_KEY_REFERENCE: &str = "premiumto_api_key";

/// The JSON API's base address. Every endpoint is `{API_BASE}/{script}.php`.
pub(crate) const API_BASE: &str = "https://api.premium.to/api/2";

/// The query parameter `getfile.php` reads the hoster URL from. `userid` and `apikey` are not
/// written here: the transfer engine adds them from the provider row's `transfer_auth`.
const LINK_PARAM: &str = "link";

/// premium.to is a multihoster: it claims any http(s) URL, and its account catalogue decides
/// which hosters the URL is sent to.
pub(crate) fn matches(scheme: &str) -> bool {
    matches!(scheme, "http" | "https")
}

/// The download endpoint for `link`, with the hoster URL percent-encoded as the `link` query
/// value. The returned address carries no credential: the engine adds `userid` and `apikey`
/// per request for `api.premium.to` only.
pub(crate) fn getfile_url(link: &str) -> String {
    format!(
        "{API_BASE}/getfile.php?{LINK_PARAM}={}",
        percent_encode(link)
    )
}

/// The host `url` points at, in lower case, when it is a plain http(s) address a plugin may
/// hand on: no embedded credentials, no backslash, no missing host.
pub(crate) fn link_host(url: &str) -> Option<String> {
    Parts::http(url).map(|parts| parts.host_lower())
}

/// Whether `host` is covered by the account's hosters catalogue: an exact hoster domain or a
/// sub-domain of one. The catalogue names the hosters' registered domains (`rapidgator.net`),
/// while links are often pasted on `www.` — both sides are stripped of a leading `www.` in
/// [`normalize_hosters`] and [`covers`] so a link on `www.rapidgator.net` is covered too.
pub(crate) fn covers(hosters: &[String], host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    hosters
        .iter()
        .any(|domain| host == domain || host.ends_with(&format!(".{domain}")))
}

/// Lower-cases, strips `www.` and trailing dots, drops empty entries, and sorts and deduplicates
/// the catalogue `hosts.php` returns.
pub(crate) fn normalize_hosters(hosters: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut normalized: Vec<String> = hosters
        .into_iter()
        .map(|host| {
            let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
            host.strip_prefix("www.").unwrap_or(&host).to_owned()
        })
        .filter(|host| !host.is_empty())
        .collect();
    normalized.sort();
    normalized.dedup();
    normalized
}

/// One JSON answer of any premium.to API endpoint. Every endpoint answers with a numeric `code`
/// (`200` on success) and a `message` on failure; the three success endpoints this plugin reads
/// add their own fields. `getfile.php`'s body is a file on success, so it is never parsed here.
#[derive(Debug, Deserialize)]
pub(crate) struct Envelope {
    /// `200` on success; the listed error codes otherwise. Absent in a document that is not a
    /// premium.to answer at all.
    #[serde(default)]
    pub(crate) code: Option<i64>,
    /// The provider's English error text, present on failures.
    #[serde(default)]
    pub(crate) message: Option<String>,
    /// `traffic.php`: remaining normal traffic in bytes.
    #[serde(default)]
    pub(crate) traffic: Option<u64>,
    /// `traffic.php`: remaining special traffic in bytes.
    #[serde(default)]
    pub(crate) specialtraffic: Option<u64>,
    /// `hosts.php`: the hosters enabled for this account.
    #[serde(default)]
    pub(crate) hosts: Option<Vec<String>>,
}

impl Envelope {
    /// Remaining traffic in bytes: `traffic + specialtraffic`, saturating. `None` when the
    /// success envelope omitted `traffic` (a malformed answer, not "zero bytes").
    pub(crate) fn traffic_left(&self) -> Option<u64> {
        self.traffic
            .map(|traffic| traffic.saturating_add(self.specialtraffic.unwrap_or(0)))
    }
}

/// Classifies a premium.to error code and its message. The branches follow the table in
/// premium.to/API.html; `has_link` changes only the retry delay of the catch-all for a code the
/// table does not name, as on the other multihoster plugins.
pub(crate) fn classify(code: i64, message: Option<&str>, has_link: bool) -> ApiFailure {
    match code {
        // The user id or API key is wrong (or was regenerated on the website).
        401 => ApiFailure::new(ErrorKind::AccountInvalid, messages::AUTH_INVALID),
        // Invalid parameters: a malformed request this plugin built wrong or a link the API
        // cannot read. Retrying the same request cannot fix it.
        400 => ApiFailure::new(ErrorKind::Permanent, messages::INVALID_PARAMETERS),
        // "Filehost is not supported": this account does not serve the hoster.
        402 => ApiFailure::new(ErrorKind::Unsupported, messages::HOST_UNSUPPORTED),
        // "Not enough traffic": an account-wide balance, so it ends in `.traffic_exhausted`.
        403 => ApiFailure::new(
            ErrorKind::RateLimited(Some(messages::TRAFFIC_EXHAUSTED_WAIT_SECONDS)),
            messages::TRAFFIC_EXHAUSTED,
        ),
        // "File not found".
        404 => ApiFailure::new(ErrorKind::Offline, messages::FILE_OFFLINE),
        // "Too many open connections": transient and account-wide, not one hoster's quota.
        429 => ApiFailure::new(
            ErrorKind::RateLimited(Some(60)),
            messages::TOO_MANY_CONNECTIONS,
        ),
        // "Currently no available premium account for this filehost": a per-host capacity
        // problem, so the code ends in `.host_unavailable` and only this hoster waits.
        500 => ApiFailure::new(ErrorKind::Transient(Some(300)), messages::HOST_UNAVAILABLE),
        other => {
            let text = message.unwrap_or("unknown error");
            ApiFailure {
                kind: if has_link {
                    ErrorKind::Transient(Some(300))
                } else {
                    ErrorKind::RateLimited(Some(600))
                },
                code: messages::API_ERROR,
                message: messages::api_error(text),
                params: vec![
                    ("api_code", other.to_string()),
                    ("message", text.to_owned()),
                ],
            }
        }
    }
}

/// How premium.to's HTTP status codes that arrive without a readable JSON body are named: the
/// classes are `plugin_common::http_status`'s, the mapping every plugin shares. A `429` or a
/// `5xx` carries the response's `Retry-After` into the wait, with this plugin's fallbacks when
/// the server states none.
pub(crate) const HTTP: HttpWords = HttpWords {
    unauthorized: messages::AUTH_INVALID,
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

/// Names a bare HTTP status whose body is not a premium.to JSON envelope: a `2xx` passes, every
/// other status becomes the matching failure in [`HTTP`].
pub(crate) fn ensure_http_status(status: u16, retry_after: Option<u64>) -> Result<(), ApiFailure> {
    HTTP.ensure_http_status(status, retry_after)
}

/// The sorted, deduplicated hosters of an envelope's `hosts` list; empty when the field is
/// absent, which callers that require it treat as an invalid response.
pub(crate) fn hosters_from(envelope: Envelope) -> Vec<String> {
    let hosts = envelope.hosts.unwrap_or_default();
    normalize_hosters(hosts)
}
