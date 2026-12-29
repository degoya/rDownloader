//! What is left of an answer beside its error table (`api/errors.rs`): the failures of this plugin
//! itself and the bare HTTP status.

pub(crate) use plugin_common::failure::{ApiFailure, ErrorKind};
use plugin_common::failure::{HttpError, HttpWords};

use super::errors::bare_http_status;
use crate::messages;

/// The response body was not the JSON this API always answers with.
pub(crate) fn invalid_response() -> ApiFailure {
    ApiFailure::new(ErrorKind::Transient(None), messages::INVALID_RESPONSE)
}

/// A URL this plugin built or the API handed back failed to parse.
pub(crate) fn invalid_url(error: &dyn std::fmt::Display) -> ApiFailure {
    plugin_common::failure::invalid_url(messages::INVALID_URL, error)
}

/// The refusal in a bare HTTP status, whose body is no JSON answer: what `api/errors.rs` says
/// about it, else the mapping every plugin shares (RD-191-07).
pub(crate) fn ensure_http_status(status: u16, retry_after: Option<u64>) -> Result<(), ApiFailure> {
    match bare_http_status(status, retry_after) {
        Some(failure) => Err(failure),
        None => HTTP.ensure_http_status(status, retry_after),
    }
}

/// How Keep2Share's codes name each class of the shared mapping.
///
/// Without a stated wait a `429` waits a minute and a `5xx` five minutes: the fallback the
/// API plugins share (RD-1120-10).
const HTTP: HttpWords = HttpWords {
    unauthorized: messages::BAD_CREDENTIALS,
    gone: messages::FILE_OFFLINE,
    unavailable: messages::FILE_OFFLINE,
    rate_limited: messages::FLOOD,
    server_error: messages::SERVER_ERROR,
    rate_limited_wait: Some(60),
    server_error_wait: Some(300),
    other: HttpError {
        code: messages::HTTP_ERROR,
        text: messages::http_error,
    },
};

#[cfg(test)]
#[path = "answer/tests.rs"]
mod tests;
