//! The provider's own answer in place of the file (RD-1630-08).
//!
//! A provider of this shape has one address for the file and for its refusal, and the refusal
//! comes with status 200: `{"code": 402, "message": "…"}`. Written to disk it would be a
//! finished download of forty bytes, and halfway through a resumed one it would be the tail of
//! somebody's film. So from the provider's own hosts, over whatever scheme and port, JSON is a
//! refusal and never a file, and it is read before a byte of the response is written.
//!
//! An answer that is declared as JSON is one whatever it holds. Under any other type, or none,
//! it is one when its whole body is a JSON object or array and no longer than [`SNIFF_BYTES`].
//! A `.json` file somebody wants loses against that when the provider sends it from its own
//! host, and arrives when it is sent from the file server the provider redirects to.
//!
//! Only the number is used. The message is foreign text that may quote the request.

use std::time::Duration;

use bytes::Bytes;
use rd_core::{Failure, FailureKind};
use reqwest::{Response, StatusCode, header};
use serde_json::Value;

use super::QueryCredential;
use crate::{
    HttpDownloadError, ProbeResult,
    deadlines::PAGE_DEADLINE,
    engine::{retry_after, stalled, status_failure},
};

/// The most of a declared JSON answer that is read.
const ANSWER_BYTES: usize = 64 * 1024;
/// The most of an undeclared body that is read before it counts as a file.
const SNIFF_BYTES: usize = 16 * 1024;

/// A response that is no refusal, and the beginning of its body that was read to see that. The
/// beginning has to be written before the rest.
pub(crate) struct Inspected {
    pub(crate) response: Response,
    pub(crate) head: Bytes,
}

impl QueryCredential {
    /// Refuses the answer of one of the provider's hosts that is JSON instead of the file.
    /// `from_provider` is [`super::Answer::from_provider`]: whether it is from one of them.
    /// `stall` is how long the server may send nothing.
    pub(crate) async fn inspect(
        &self,
        mut response: Response,
        from_provider: bool,
        stall: Duration,
    ) -> Result<Inspected, HttpDownloadError> {
        let status = response.status();
        // Both say that the resumed file is no longer the same, which the engine handles.
        let remote_changed = matches!(
            status,
            StatusCode::PRECONDITION_FAILED | StatusCode::RANGE_NOT_SATISFIABLE
        );
        if !from_provider || status.is_redirection() || remote_changed {
            return Ok(Inspected {
                response,
                head: Bytes::new(),
            });
        }
        let retry = retry_after(response.headers());
        if declares_json(content_type(&response)) {
            let plain = (!status.is_success()).then(|| status_failure(status, response.headers()));
            return Err(match (self.read_answer(&mut response).await, plain) {
                (Ok(Some(code)), _) if DOCUMENTED.contains(&code) => refusal(code, retry),
                (_, Some(plain)) => plain,
                (Ok(code), None) => refusal(code.unwrap_or(status.as_u16()), retry),
                (Err(error), None) => error,
            });
        }
        let mut head = Vec::new();
        // A ranged answer as well: no part of a file but a whole one is JSON from end to end.
        let undeclared = status.is_success()
            && response
                .content_length()
                .is_none_or(|length| length <= SNIFF_BYTES as u64);
        if undeclared {
            while may_be_json(&head) && head.len() <= SNIFF_BYTES {
                match self.next(&mut response, stall).await? {
                    Some(bytes) => head.extend_from_slice(&bytes),
                    None => break,
                }
            }
            if let Some(code) = whole_answer(&head) {
                return Err(refusal(code.unwrap_or(status.as_u16()), retry));
            }
        }
        Ok(Inspected {
            response,
            head: head.into(),
        })
    }

    /// The next piece of the body, or `None` at its end.
    async fn next(
        &self,
        response: &mut Response,
        stall: Duration,
    ) -> Result<Option<Bytes>, HttpDownloadError> {
        tokio::time::timeout(stall, response.chunk())
            .await
            .map_err(|_| stalled("the server stopped sending data"))?
            .map_err(|error| self.network(error))
    }

    /// The number a declared JSON answer gives, `None` when it gives none.
    async fn read_answer(&self, response: &mut Response) -> Result<Option<u16>, HttpDownloadError> {
        let mut body = Vec::new();
        let read = async {
            while body.len() < ANSWER_BYTES {
                match self.next(response, PAGE_DEADLINE).await? {
                    Some(bytes) => body.extend_from_slice(&bytes),
                    None => break,
                }
            }
            Ok::<_, HttpDownloadError>(())
        };
        tokio::time::timeout(PAGE_DEADLINE, read)
            .await
            .map_err(|_| stalled("the server stopped sending data"))??;
        Ok(serde_json::from_slice::<Value>(without_mark(&body))
            .ok()
            .and_then(|answer| number(&answer)))
    }

    /// Whether the answer to a `HEAD` is enough to plan the transfer by. From one of the
    /// provider's hosts a page or JSON is not: only the `GET` brings the number that says why.
    pub(crate) fn accepts_head(&self, probe: &ProbeResult) -> bool {
        !self.serves(&probe.final_url)
            || (probe.looks_downloadable() && !declares_json(probe.content_type.as_deref()))
    }
}

fn content_type(response: &Response) -> Option<&str> {
    response.headers().get(header::CONTENT_TYPE)?.to_str().ok()
}

fn declares_json(content_type: Option<&str>) -> bool {
    let essence = content_type
        .and_then(|value| value.split(';').next())
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    matches!(essence.as_str(), "application/json" | "text/json") || essence.ends_with("+json")
}

/// Whether `head` is empty so far or begins like a JSON object or array.
fn may_be_json(head: &[u8]) -> bool {
    // A byte order mark that has not arrived whole yet.
    if head.len() < 3 && b"\xef\xbb\xbf".starts_with(head) {
        return true;
    }
    without_mark(head)
        .iter()
        .find(|byte| !byte.is_ascii_whitespace())
        .is_none_or(|byte| matches!(byte, b'{' | b'['))
}

fn without_mark(body: &[u8]) -> &[u8] {
    body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(body)
}

/// Whether an undeclared body is a refusal: any whole JSON object or array. The inner value is
/// its number, `None` when it gives none that a status has.
fn whole_answer(body: &[u8]) -> Option<Option<u16>> {
    let answer = serde_json::from_slice::<Value>(without_mark(body)).ok()?;
    (answer.is_object() || answer.is_array()).then(|| number(&answer))
}

/// `code`, written as a number or as a string of digits, when it is a three-digit one.
fn number(answer: &Value) -> Option<u16> {
    let code = answer.get("code")?;
    let text = || code.as_str()?.trim().parse::<u64>().ok();
    code.as_u64()
        .or_else(text)
        .and_then(|code| u16::try_from(code).ok())
        .filter(|code| (100..=999).contains(code))
}

/// The numbers a refusal is known by; under an error status any other number keeps the kind
/// that status has, and under a status of success it is a plain refusal.
const DOCUMENTED: [u16; 7] = [400, 401, 402, 403, 404, 429, 500];

/// The code of a provider's "too many open connections" (number 429). It means what a `503`
/// means elsewhere: the chunk, or the file, waits for a connection of the account's others.
pub const CODE_TOO_MANY_CONNECTIONS: &str = "download.provider.too_many_connections";

/// How long the account waits once its traffic is used up, when the server names no time.
const TRAFFIC_WAIT: u64 = 3600;
/// The wait after "too many open connections".
const CONNECTIONS_WAIT: u64 = 60;
/// The wait when the provider has no account of its own free for the hoster.
const HOST_WAIT: u64 = 300;

/// The failure for the number a provider answered with. `retry` is the server's `Retry-After`.
///
/// The ends of the codes are read by the queue: `.traffic_exhausted` holds the account
/// (`rd_core::is_account_traffic_exhausted`), `.host_unsupported` and `.host_unavailable` only
/// the account for this hoster (`rd_core::is_host_hold`).
fn refusal(code: u16, retry: Option<u64>) -> HttpDownloadError {
    let wait = |seconds: u64| Some(retry.unwrap_or(seconds));
    let (kind, stable, message) = match code {
        401 => (
            FailureKind::AccountInvalid,
            "download.provider.credentials_refused",
            "The provider refused the account's user name or key",
        ),
        402 => (
            FailureKind::Unsupported,
            "download.provider.host_unsupported",
            "The provider does not support this file host",
        ),
        403 => (
            FailureKind::RateLimited {
                retry_after_seconds: wait(TRAFFIC_WAIT),
            },
            "download.provider.traffic_exhausted",
            "The account's traffic at the provider is used up",
        ),
        404 => (
            FailureKind::Offline,
            "download.provider.file_offline",
            "The provider reports that the file is not available",
        ),
        429 => (
            FailureKind::RateLimited {
                retry_after_seconds: wait(CONNECTIONS_WAIT),
            },
            CODE_TOO_MANY_CONNECTIONS,
            "The provider reports too many open connections",
        ),
        500 => (
            FailureKind::Transient {
                retry_after_seconds: wait(HOST_WAIT),
            },
            "download.provider.host_unavailable",
            "The provider cannot serve this file host right now",
        ),
        _ => (
            FailureKind::Permanent,
            "download.provider.refused",
            "The provider sent an error message instead of the file",
        ),
    };
    Failure::coded(kind, stable, format!("{message} (code {code})"))
        .with_param("code", code)
        .into()
}

#[cfg(test)]
#[path = "answer_tests.rs"]
mod tests;
