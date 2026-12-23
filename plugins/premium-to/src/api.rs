//! Target-independent Premium.to logic: addresses, answers and the failure classification.
//!
//! Written after the published description, <https://premium.to/API.html> (read on 2026-12-22);
//! the download confirmed with a real account by a user on 2026-12-23. What it states:
//!
//! - every method takes `userid` and `apikey` as parameters of its address;
//! - every answer is JSON with a `code`, an error included, under HTTP `200`; only
//!   `getfile.php` may answer with the file or with a redirect to another server.
//!
//! What it leaves open, and what this plugin assumes:
//!
//! - **HTTPS.** Only `http://api.premium.to` is written there. The host answers over TLS too, and
//!   nothing else is used: the key is part of the address.
//! - **The unit of `traffic` and `specialtraffic`** is not named. Bytes: the two methods that count
//!   in another unit say so in their parameter (`megabyte`, `gigabyte`), these fields do not, and
//!   an account of a user is reported to answer in bytes. The two are added up, since nothing says
//!   which hoster draws on which.
//! - **Numbers** may arrive as strings; both are read.

use plugin_common::encode::percent_encode;
use plugin_common::failure::{ApiFailure, ErrorKind, HttpError, HttpWords};
use serde_json::{Map, Value};

use crate::messages;

/// The provider row's `secret_reference`. The value never reaches this plugin.
pub(crate) const API_KEY_REFERENCE: &str = "premiumto_api_key";

pub(crate) const API_BASE: &str = "https://api.premium.to/api/2";

/// How long an account without traffic waits before it is asked again, in seconds. The
/// description names no time; this is the wait the other plugins use for a used-up quota.
const TRAFFIC_WAIT: u64 = 3600;
/// The wait after "Too many open connections", in seconds.
const CONNECTIONS_WAIT: u64 = 60;
/// The wait when no premium account is available for a file host, in seconds.
const HOST_WAIT: u64 = 300;

/// Premium.to is a multihoster: any http(s) address is a candidate.
pub(crate) fn matches(scheme: &str) -> bool {
    matches!(scheme, "http" | "https")
}

/// The address `link` is downloaded from, without credentials: the download engine adds the
/// parameters the manifest's `transfer_query` names. `link` is encoded as a whole, so nothing in
/// it can become a parameter of this address.
pub(crate) fn file_address(link: &str) -> String {
    format!("{API_BASE}/getfile.php?link={}", percent_encode(link))
}

/// Reads an answer: its fields, or the failure it describes. The document's `code` is believed
/// before the HTTP status, because the service reports its errors under HTTP `200`.
pub(crate) fn parse_answer(
    status: u16,
    retry_after: Option<u64>,
    body: &[u8],
) -> Result<Map<String, Value>, ApiFailure> {
    let fields = match serde_json::from_slice(body) {
        Ok(Value::Object(fields)) => Some(fields),
        _ => None,
    };
    let code = fields
        .as_ref()
        .and_then(|fields| fields.get("code"))
        .and_then(integer);
    if let Some(code) = code
        && code != 200
    {
        return Err(classify_code(code));
    }
    HTTP.ensure_http_status(status, retry_after)?;
    fields.ok_or_else(invalid_response)
}

/// The documented error codes. A provider's sentence beside an unknown code is not repeated.
pub(crate) fn classify_code(code: i64) -> ApiFailure {
    match code {
        400 => ApiFailure::new(ErrorKind::Permanent, messages::INVALID_REQUEST),
        401 => ApiFailure::new(ErrorKind::AccountInvalid, messages::BAD_CREDENTIALS),
        402 => ApiFailure::new(ErrorKind::Unsupported, messages::HOST_UNSUPPORTED),
        403 => ApiFailure::new(
            ErrorKind::RateLimited(Some(TRAFFIC_WAIT)),
            messages::TRAFFIC_EXHAUSTED,
        ),
        404 => ApiFailure::new(ErrorKind::Offline, messages::FILE_OFFLINE),
        429 => ApiFailure::new(
            ErrorKind::RateLimited(Some(CONNECTIONS_WAIT)),
            messages::TOO_MANY_CONNECTIONS,
        ),
        500 => ApiFailure::new(
            ErrorKind::Transient(Some(HOST_WAIT)),
            messages::HOST_UNAVAILABLE,
        ),
        other => {
            let text = messages::api_error(other);
            ApiFailure::with_api_code(
                ErrorKind::Permanent,
                (messages::API_ERROR, text.as_str()),
                other,
            )
        }
    }
}

/// What `traffic.php` leaves the account, in bytes (assumed, see the module text): `traffic` and
/// `specialtraffic` together. A field that is absent or unreadable counts as nothing; without either the answer is not one.
pub(crate) fn traffic_left(fields: &Map<String, Value>) -> Result<u64, ApiFailure> {
    let read = |name: &str| fields.get(name).and_then(integer);
    let (traffic, special) = (read("traffic"), read("specialtraffic"));
    if traffic.is_none() && special.is_none() {
        return Err(invalid_response());
    }
    Ok([traffic, special]
        .into_iter()
        .flatten()
        .map(|value| u64::try_from(value).unwrap_or(0))
        .fold(0_u64, u64::saturating_add))
}

/// The hosters of `hosts.php`, lower-case, sorted and without duplicates. An entry that is not a
/// host name is left out; an answer without the list is refused, so a broken one never reads as
/// "this account serves nothing".
pub(crate) fn hosters(fields: &Map<String, Value>) -> Result<Vec<String>, ApiFailure> {
    let entries = fields
        .get("hosts")
        .and_then(Value::as_array)
        .ok_or_else(invalid_response)?;
    let mut hosts: Vec<String> = entries
        .iter()
        .filter_map(Value::as_str)
        .map(|host| host.trim().to_ascii_lowercase())
        .map(|host| host.strip_prefix("www.").unwrap_or(&host).to_owned())
        .filter(|host| host.contains('.') && !host.contains(['/', ' ']))
        .collect();
    hosts.sort_unstable();
    hosts.dedup();
    Ok(hosts)
}

/// A whole number sent as a JSON number or as text; a fraction is cut off.
#[allow(clippy::cast_possible_truncation)]
fn integer(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            // Beyond `i64` or with a fraction; the cast saturates.
            .or_else(|| number.as_f64().map(|value| value as i64)),
        Value::String(text) => {
            let text = text.trim();
            text.parse::<i64>().ok().or_else(|| {
                text.parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite())
                    .map(|value| value as i64)
            })
        }
        _ => None,
    }
}

pub(crate) fn invalid_response() -> ApiFailure {
    ApiFailure::new(ErrorKind::Transient(None), messages::INVALID_RESPONSE)
}

/// How an HTTP status is named when no document in the answer explains it: the classes are
/// `plugin_common`'s, shared by every plugin.
const HTTP: HttpWords = HttpWords {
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
