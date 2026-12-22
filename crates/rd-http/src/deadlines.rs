//! How long a server may say nothing, in one place (RD-1560-04, RD-1620-13).
//!
//! Every wait of this crate for an answer ends on its own: a server that accepts a request and
//! stays silent would otherwise hold the file, its place in the queue and its host slot until the
//! process ends. The numbers are silences or, for the page that is only quoted, a whole read; a
//! transfer that goes on, however slowly, is never cut by one of them.

use std::time::Duration;

/// How long a server may send nothing — no answer to the request, no byte of the body —
/// before a chunk or a probe gives up with a transient failure and the queue retries it
/// (RD-1560-04).
///
/// Generous on purpose: a hoster that assembles a file before its first byte, or a slow link
/// under load, is not a dead connection. Without any deadline a silently dropped connection
/// held its file and its host slot until the process ended. The probe's ranged `GET` waits as
/// long as a chunk does, because it is the same request to the same hoster and may be the one
/// the file is assembled for.
pub(crate) const STALL_TIMEOUT: Duration = Duration::from_secs(120);

/// How long a `HEAD` may go unanswered before the probe asks with its ranged GET instead:
/// mega.nz never answers one, and a link check waited on it with no end (RD-1490-13).
const HEAD_DEADLINE: Duration = Duration::from_secs(8);

/// How long reading the beginning of a page may take as a whole, request included. The page is
/// only quoted in an error message: the failure is certain without it, so it is worth no more
/// than the link check gives a document it needs.
pub(crate) const PAGE_DEADLINE: Duration = Duration::from_secs(30);

/// The deadlines of one probe; shorter only in a test.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ProbeDeadlines {
    /// For the answer to the `HEAD`; past it the ranged `GET` is asked.
    pub(crate) head: Duration,
    /// For the answer to the ranged `GET`; past it the probe fails.
    pub(crate) answer: Duration,
}

impl ProbeDeadlines {
    pub(crate) const PROBE: Self = Self {
        head: HEAD_DEADLINE,
        answer: STALL_TIMEOUT,
    };
}
