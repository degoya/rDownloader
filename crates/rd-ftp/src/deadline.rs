//! How long a server may stay silent, and how much a listing may hold (RD-1620-13).
//!
//! A control connection waits for a reply at every step, and a server that accepts the
//! connection and says nothing more would hold a queue slot or a link check for good. Every step
//! therefore has the configured timeout of the remote settings (60 s, 5-600 s) for itself: a
//! transfer that goes on, however slowly, is never cut, since each of its reads starts the time
//! again. A listing is bounded in its size as well, because one that never ends is never silent.

use std::{future::Future, io, time::Duration};

use rd_core::{MAX_REMOTE_ENTRIES, MAX_REMOTE_PATH};
use suppaftp::{FtpError, FtpResult};
use tokio_util::sync::CancellationToken;

/// The longest a server gets for a reply nothing depends on: the one to `QUIT`, and the one to a
/// transfer that was stopped. Enough for any living server, short enough for a pause.
pub(crate) const GOODBYE: Duration = Duration::from_secs(5);

/// The longest line a listing may hold: a path of the longest accepted length and as much again
/// for the facts before it.
pub(crate) const MAX_LINE_BYTES: usize = 2 * MAX_REMOTE_PATH;

/// The most lines read from one directory. A review ends at [`MAX_REMOTE_ENTRIES`], which stops
/// the reading first; this bounds a listing whose lines name nothing usable.
pub(crate) const MAX_LISTING_LINES: usize = 4 * MAX_REMOTE_ENTRIES;

/// The most bytes read from one directory: over 3 KiB for each entry a review holds.
pub(crate) const MAX_LISTING_BYTES: usize = 16 * 1024 * 1024;

/// Runs one step of the protocol, which has `limit` to end.
pub(crate) async fn within<T>(
    limit: Duration,
    step: impl Future<Output = FtpResult<T>>,
) -> FtpResult<T> {
    tokio::time::timeout(limit, step)
        .await
        .unwrap_or_else(|_| Err(no_answer()))
}

/// What `step` answers, or `None` once the queue stopped the transfer.
pub(crate) async fn unless_stopped<T>(
    cancellation: &CancellationToken,
    step: impl Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        biased;
        () = cancellation.cancelled() => None,
        result = step => Some(result),
    }
}

/// The server did not answer in time, as the error every other broken connection has.
pub(crate) fn no_answer() -> FtpError {
    FtpError::ConnectionError(io::Error::new(
        io::ErrorKind::TimedOut,
        "the FTP server did not answer in time",
    ))
}

/// Whether `result` ended because the server did not answer in time.
pub(crate) fn unanswered<T>(result: &FtpResult<T>) -> bool {
    matches!(result, Err(FtpError::ConnectionError(error)) if error.kind() == io::ErrorKind::TimedOut)
}
