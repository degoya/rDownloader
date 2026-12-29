// Single facts, named below, come from JDownloader's source,
// jd/plugins/hoster/K2SApi.java (GPL-3.0); no code of it (NOTICE).

//! What an error of the `Keep2Share` API (v2) means for the queue.
//!
//! Written from: the provider's API documentation (<https://keep2share.github.io/api/>) and the
//! constant names in its own PHP package
//! (<https://raw.githubusercontent.com/keep2share/api/master/Keep2ShareAPI.php>, version 2.1), both
//! read on 2026-12-28. We know the field `timeRemaining` and its unit only through the source code
//! of `JDownloader` (GPLv3); we use that fact, no code. The provider states no waiting time for any
//! error, so all waits are our choice.

use serde_json::Value;

use crate::messages;
use plugin_common::FailureKind as ErrorKind;
use plugin_common::failure::ApiFailure;
use plugin_common::waits::{self, ALLOWANCE, LOCK, PAUSE};

/// The fields of an answer that tell success from failure.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ErrorProbe {
    pub(crate) status: Option<String>,
    /// `errorCode`: a number, or for some login errors a name.
    pub(crate) error_code: Option<Value>,
    /// Modelled on an HTTP status.
    pub(crate) code: Option<i64>,
    pub(crate) message: Option<String>,
    pub(crate) errors: Option<Vec<SubError>>,
}

/// One entry of `errors`. Its `code` counts on its own: 1 here is not `errorCode` 1.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SubError {
    pub(crate) code: Option<i64>,
    pub(crate) message: Option<String>,
    /// `timeRemaining`: seconds as text, sometimes with decimals.
    pub(crate) time_remaining: Option<String>,
}

impl ErrorProbe {
    /// Picks the fields out of an answer. A field of an unexpected type counts as missing, and an
    /// entry of `errors` that is a plain text becomes a message without a code.
    #[must_use]
    pub(crate) fn from_json(answer: &Value) -> Self {
        Self {
            status: text(&answer["status"]),
            error_code: Some(&answer["errorCode"])
                .filter(|code| !code.is_null())
                .cloned(),
            code: number(&answer["code"]),
            message: text(&answer["message"]),
            errors: answer["errors"]
                .as_array()
                .map(|all| all.iter().map(SubError::from_json).collect()),
        }
    }

    /// The longest time the answer states.
    fn wait(&self) -> Option<u64> {
        self.errors
            .iter()
            .flatten()
            .filter_map(SubError::wait)
            .max()
    }
}

impl SubError {
    fn from_json(entry: &Value) -> Self {
        Self {
            code: number(&entry["code"]),
            message: text(entry).or_else(|| text(&entry["message"])),
            time_remaining: match &entry["timeRemaining"] {
                Value::Number(seconds) => Some(seconds.to_string()),
                other => text(other),
            },
        }
    }

    fn wait(&self) -> Option<u64> {
        waits::round_up(self.time_remaining.as_deref()?).and_then(waits::accept)
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn number(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str()?.trim().parse().ok())
}

/// The failure an answer reports, or `None` if it reports success.
#[must_use]
pub(crate) fn error_from_probe(probe: &ErrorProbe) -> Option<ApiFailure> {
    let status = probe.status.as_deref().map_or("", str::trim);
    if status.eq_ignore_ascii_case("success") {
        return None;
    }
    let says_error = status.eq_ignore_ascii_case("error");
    match probe.error_code.as_ref().filter(|code| !code.is_null()) {
        Some(code) => match number(code) {
            Some(0) if !says_error => None,
            Some(code) => Some(by_number(code, probe)),
            None => Some(by_name(code, probe)),
        },
        None if says_error || probe.code.is_some_and(|code| code >= 400) => {
            Some(by_http_code(probe))
        }
        None => None,
    }
}

/// `errorCode` as a number, grouped by what the queue has to do.
fn by_number(code: i64, probe: &ErrorProbe) -> ApiFailure {
    use ErrorKind::{
        AccountInvalid, AuthRequired, CaptchaFailed, IpBlocked, NeedsCaptcha, Offline, Permanent,
        Unsupported,
    };
    let stated = probe.wait();
    let plain = ApiFailure::new;
    match code {
        // A faulty request: the same one gets the same answer. 2 and 3 mean this in some methods
        // and a limit in `getUrl`, so this has to be asked first.
        2 | 3 if blames_the_request(probe) => in_their_words(Permanent, code, probe),
        4 => in_their_words(Permanent, code, probe),

        1 => allowance(messages::DOWNLOAD_LIMIT_REACHED, stated),
        2 => allowance(messages::TRAFFIC_EXHAUSTED, stated),

        // A better account gets the file.
        3 | 43 => plain(AuthRequired, messages::PREMIUM_REQUIRED),

        // A new sign-in is the way out, also when the session belongs to another address (75).
        10 | 11 | 75 => plain(AccountInvalid, messages::SESSION_INVALID),

        // The file is gone or blocked.
        20 | 22 => plain(Offline, messages::FILE_OFFLINE),
        // The address of a folder; another plugin may be able to list it.
        23 => in_their_words(Unsupported, code, probe),

        30 => plain(NeedsCaptcha, messages::LOGIN_CAPTCHA),
        31 => plain(CaptchaFailed, messages::CAPTCHA_REJECTED),
        // Another captcha than 30, asked for at the login from a doubtful address. We cannot send
        // its answer, and each file that signed in again would add to the count behind 71.
        33 => plain(AccountInvalid, messages::LOGIN_CAPTCHA),
        // A new key means starting again, perhaps with another paid captcha. So the few tries of a
        // refused captcha, not the many of a passing fault.
        40 => plain(CaptchaFailed, messages::FILE_NOT_READY),

        // These two name no cause, so a reason beside them is more exact.
        21 | 42 => reason(probe).unwrap_or_else(|| not_ready(code, probe)),
        // "Need wait for free": the free way, hence the address.
        41 => reason(probe).unwrap_or_else(|| {
            plain(
                IpBlocked(Some(stated.unwrap_or(PAUSE))),
                messages::DOWNLOAD_WAIT,
            )
        }),

        // The account: wrong password; banned or stolen, for which we have no text of our own.
        70 => plain(AccountInvalid, messages::BAD_CREDENTIALS),
        72 | 76 => in_their_words(AccountInvalid, code, probe),
        // Every sign-in may count as an attempt, so these two wait for as long as a lock.
        71 => limited(messages::FLOOD, stated.unwrap_or(LOCK)),
        74 => in_their_words(waiting(probe, Some(LOCK)), code, probe),
        // The network, not the account. Our choice: seldom enough not to annoy, often enough to
        // notice that the connection has changed.
        73 | 77 => plain(
            IpBlocked(Some(stated.unwrap_or(ALLOWANCE))),
            messages::NETWORK_RESTRICTED,
        ),

        _ => reason(probe).unwrap_or_else(|| in_their_words(waiting(probe, None), code, probe)),
    }
}

/// A stated time is a wait and spends no try, whatever the reason beside it means. Without one the
/// cause may be a fault, whose tries have to end; `ours` is the time between them.
fn waiting(probe: &ErrorProbe, ours: Option<u64>) -> ErrorKind {
    probe.wait().map_or(ErrorKind::Transient(ours), |seconds| {
        ErrorKind::RateLimited(Some(seconds))
    })
}

fn limited(message: (&'static str, &str), seconds: u64) -> ApiFailure {
    ApiFailure::new(ErrorKind::RateLimited(Some(seconds)), message)
}

/// A used-up allowance. `available_traffic` counts for "the current date", hence a daily one; when
/// it is refilled is not documented, nor whether it belongs to the account or to the address. We
/// report the account; a caller without one turns this into a limit on the address.
fn allowance(message: (&'static str, &str), stated: Option<u64>) -> ApiFailure {
    limited(message, stated.unwrap_or(ALLOWANCE))
}

fn blames_the_request(probe: &ErrorProbe) -> bool {
    let message = probe.message.as_deref().unwrap_or("").to_lowercase();
    probe.code == Some(400) || message.contains("param")
}

/// What the documented reasons in `errors` amount to. One that no waiting removes decides,
/// otherwise the longest wait, be it stated beside a reason we do not know.
fn reason(probe: &ErrorProbe) -> Option<ApiFailure> {
    let known = || probe.errors.iter().flatten().filter_map(by_reason);
    let lasting = known().find(|failure| !matches!(failure.kind, ErrorKind::RateLimited(_)));
    let wait_of = |failure: &ApiFailure| match failure.kind {
        ErrorKind::RateLimited(seconds) => seconds,
        _ => None,
    };
    lasting.or_else(|| {
        let mut longest = known().max_by_key(wait_of)?;
        longest.kind = ErrorKind::RateLimited(wait_of(&longest).max(probe.wait()));
        Some(longest)
    })
}

/// The documentation knows these reasons and no others (4, 5 and 6 are missing in it).
fn by_reason(reason: &SubError) -> Option<ApiFailure> {
    Some(match reason.code? {
        1 => allowance(messages::DOWNLOAD_LIMIT_REACHED, reason.wait()),
        2 => allowance(messages::TRAFFIC_EXHAUSTED, reason.wait()),
        // Too large for free users, or premium only.
        3 | 7 => ApiFailure::new(ErrorKind::AuthRequired, messages::PREMIUM_REQUIRED),
        8 => ApiFailure::new(ErrorKind::Permanent, messages::PRIVATE_FILE),
        // For subscribers of a store: premium would not help, so do not name it.
        9 => ApiFailure::new(ErrorKind::AuthRequired, messages::NO_ACCESS),
        _ => return None,
    })
}

/// Unavailable without a documented reason. Not known to be gone, so worth another look.
fn not_ready(code: i64, probe: &ErrorProbe) -> ApiFailure {
    let kind = waiting(probe, Some(PAUSE));
    let reasons = reasons(probe);
    if !reasons.is_empty() {
        return spoken(kind, code, reasons);
    }
    let timed = matches!(kind, ErrorKind::RateLimited(_));
    ApiFailure::new(
        kind,
        if timed {
            messages::DOWNLOAD_WAIT
        } else {
            messages::FILE_NOT_READY
        },
    )
}

/// `errorCode` as a name: the address is banned after many wrong captchas.
///
/// The documentation says "temporary" for the first and "permanently" for the second, whose name
/// says "daily"; no time for either. It was wrong captchas that led here, and asking again sends
/// none, so nothing speaks for staying away longer than for a fault or a daily allowance.
fn by_name(code: &Value, probe: &ErrorProbe) -> ApiFailure {
    let name = code
        .as_str()
        .map_or_else(|| code.to_string(), |name| name.trim().to_lowercase());
    let ours = match name.as_str() {
        "captcha_need_wait" => PAUSE,
        "captcha_need_wait_daily" => ALLOWANCE,
        _ => {
            return reason(probe).unwrap_or_else(|| {
                let parts = [name, their_text(probe)];
                let said = parts
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>();
                spoken(
                    waiting(probe, None),
                    probe.code.unwrap_or(0),
                    said.join(": "),
                )
            });
        }
    };
    let kind = ErrorKind::IpBlocked(Some(probe.wait().unwrap_or(ours)));
    ApiFailure::new(kind, messages::FLOOD)
}

/// An error without `errorCode`: a documented reason, else only the HTTP-like number is left.
fn by_http_code(probe: &ErrorProbe) -> ApiFailure {
    if let Some(failure) = reason(probe) {
        return failure;
    }
    let stated = probe.wait();
    match probe.code.unwrap_or(0) {
        // The provider's own package signs in again after 403.
        401 | 403 => ApiFailure::new(ErrorKind::AccountInvalid, messages::SESSION_INVALID),
        429 => limited(messages::FLOOD, stated.unwrap_or(PAUSE)),
        500..=599 => ApiFailure::new(waiting(probe, None), messages::SERVER_ERROR),
        code => in_their_words(waiting(probe, None), code, probe),
    }
}

/// Statuses without a readable answer that we take differently from the usual.
///
/// The API gives its reasons as JSON, so a refusal without them says nothing final about the file:
/// it is tried again. `retry_after`: seconds the answer asks for.
#[must_use]
pub(crate) fn bare_http_status(status: u16, retry_after: Option<u64>) -> Option<ApiFailure> {
    let message = match status {
        401 | 404 | 410 | 429 | 451 => return None,
        // Read as a guard in front of the API, which judges the connection, not the account.
        403 => messages::NETWORK_RESTRICTED,
        // The status of every refused download, here with its reason lost.
        406 => messages::FILE_NOT_READY,
        // Among them 400, which the API also uses for a passing ban.
        400..=499 => messages::INVALID_RESPONSE,
        _ => return None,
    };
    let seconds = retry_after.and_then(waits::accept).unwrap_or(PAUSE);
    Some(ApiFailure::new(
        ErrorKind::Transient(Some(seconds)),
        message,
    ))
}

/// The text of the service: its message, else the reasons in `errors`.
fn their_text(probe: &ErrorProbe) -> String {
    let message = probe.message.as_deref().map_or("", str::trim);
    if message.is_empty() {
        reasons(probe)
    } else {
        message.to_owned()
    }
}

fn reasons(probe: &ErrorProbe) -> String {
    let texts = probe
        .errors
        .iter()
        .flatten()
        .filter_map(|reason| reason.message.as_deref());
    texts
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("; ")
}

fn in_their_words(kind: ErrorKind, code: i64, probe: &ErrorProbe) -> ApiFailure {
    spoken(kind, code, their_text(probe))
}

fn spoken(kind: ErrorKind, code: i64, message: String) -> ApiFailure {
    let mut failure = ApiFailure::new(
        kind,
        (messages::API_ERROR, &messages::api_error(code, &message)),
    );
    failure.params = vec![("api_status", code.to_string()), ("message", message)];
    failure
}

#[cfg(test)]
#[path = "errors/tests.rs"]
mod tests;
