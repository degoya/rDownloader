//! How a response or a transport error becomes a classified [`Failure`].

use rd_core::{Failure, FailureKind};
use reqwest::{StatusCode, header};

use super::HttpDownloadError;

pub(super) fn header_text(
    response: &reqwest::Response,
    name: &header::HeaderName,
) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

/// A response that carries a page instead of the file.
///
/// Transient on purpose: a hoster's "please wait" notice is gone a minute later, and the
/// user already knows this wording from the online check.
pub(super) fn not_a_file(content_type: Option<String>) -> HttpDownloadError {
    let content_type = content_type.unwrap_or_else(|| "unknown".to_owned());
    let message = format!("The server returned {content_type} instead of the requested part");
    Failure::coded(
        FailureKind::Transient {
            retry_after_seconds: None,
        },
        "download.not_a_file",
        message,
    )
    .with_param("content_type", content_type)
    .into()
}

pub(crate) fn network_failure(error: reqwest::Error) -> HttpDownloadError {
    // A guarded client refused the address (RD-150-03): not a network that is down, and not
    // worth another attempt — the address will point at the same place next time.
    if crate::is_refusal(&error) {
        return Failure::coded(
            FailureKind::Permanent,
            rd_core::CODE_INTERNAL_ADDRESS,
            "The source points at an address a remote document may not reach",
        )
        .into();
    }
    // The proxy would not open the tunnel to the checked address (RD-1320-07).
    if let Some(failure) = crate::tunnel_failure(&error) {
        return failure.into();
    }
    // A name this machine could not resolve, behind a proxy that is handed checked addresses
    // only (RD-1330-01): the network's resolver, not the server, and not worth hiding as a
    // network failure.
    if let Some(failure) = crate::unresolved_failure(&error) {
        return failure.into();
    }
    let category = if error.is_connect() {
        FailureKind::Offline
    } else {
        FailureKind::Transient {
            retry_after_seconds: None,
        }
    };
    // `reqwest::Error`'s `Display` appends " for url (...)" with the fully expanded URL,
    // which for a presigned CDN link carries the signature in its query string. The message
    // is persisted in `downloads.last_error_json` and broadcast on SSE, so strip the URL and
    // redact whatever the remaining text still quotes.
    let message = rd_core::error_with_causes(&error.without_url());
    Failure::coded(category, "download.network_failed", message.clone())
        .with_param("detail", message)
        .into()
}

/// A server that sent nothing for [`super::STALL_TIMEOUT`] (RD-1560-04): transient, like
/// any other connection that broke, with the code and wording a mirror that stops sending
/// already reports (`range_source`).
pub(crate) fn stalled(detail: &str) -> HttpDownloadError {
    Failure::coded(
        FailureKind::Transient {
            retry_after_seconds: None,
        },
        "download.network_failed",
        detail,
    )
    .with_param("detail", detail)
    .into()
}

/// Whether `error` is a server's refusal of one more connection (RD-1600-09): a `503 Service
/// Unavailable` answer from one that limits the connections of one client, or a provider's own
/// answer that says so (RD-1630-08).
pub(crate) fn is_connection_refused(error: &HttpDownloadError) -> bool {
    let HttpDownloadError::Failure(failure) = error else {
        return false;
    };
    match failure.code.as_deref() {
        Some("download.http_status") => failure
            .params
            .get("status")
            .is_some_and(|status| status.starts_with("503")),
        code => code == Some(crate::CODE_TOO_MANY_CONNECTIONS),
    }
}

/// The seconds a `Retry-After` header names.
pub(crate) fn retry_after(headers: &header::HeaderMap) -> Option<u64> {
    headers
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        // The server's word, capped where it is read: everything downstream turns it into a
        // due time, and an unbounded one parked or panicked the download (audit 1.9.1, TR-01).
        .map(rd_core::clamp_retry_after)
}

pub(crate) fn status_failure(status: StatusCode, headers: &header::HeaderMap) -> HttpDownloadError {
    let retry_after_seconds = retry_after(headers);
    let category = match status.as_u16() {
        401 => FailureKind::AuthRequired,
        403 => FailureKind::AccountInvalid,
        404 | 410 => FailureKind::Permanent,
        429 => FailureKind::RateLimited {
            retry_after_seconds,
        },
        500..=599 => FailureKind::Transient {
            retry_after_seconds,
        },
        _ => FailureKind::Permanent,
    };
    Failure::coded(category, "download.http_status", format!("HTTP {status}"))
        .with_param("status", status)
        .into()
}

impl HttpDownloadError {
    /// Whether the server, or the provider in its place, answered, and not with the part of the
    /// file it was asked for.
    pub(super) fn is_an_answer(&self) -> bool {
        match self {
            Self::RangeIgnored | Self::RemoteChanged => true,
            Self::Failure(failure) => failure.code.as_deref().is_some_and(|code| {
                matches!(
                    code,
                    "download.http_status"
                        | "download.not_a_file"
                        | "download.redirect_not_allowed"
                ) || code.starts_with("download.provider.")
            }),
            Self::Internal(_) | Self::Local(_) => false,
        }
    }

    /// Whether the address does not work a second time. A busy server, a full account and a
    /// connection that broke are no such refusal and say themselves when to ask again.
    pub(super) fn refuses_the_link(&self) -> bool {
        self.refuses_continuation()
            || self.is_an_answer()
                && matches!(self, Self::Failure(failure) if failure.category == FailureKind::Offline)
    }

    /// Whether the server answered and would not hand out the rest of the file, where it might
    /// still send it from the start: another version, no parts, a page or a refusal in their
    /// place. A connection that broke and a server that is busy say nothing of the kind.
    #[must_use]
    pub fn refuses_continuation(&self) -> bool {
        match self {
            Self::RangeIgnored | Self::RemoteChanged => true,
            Self::Failure(failure) => {
                failure.code.as_deref() == Some("download.not_a_file")
                    || !matches!(
                        failure.category,
                        FailureKind::Transient { .. }
                            | FailureKind::RateLimited { .. }
                            | FailureKind::Offline
                    )
            }
            Self::Internal(_) | Self::Local(_) => false,
        }
    }
}
