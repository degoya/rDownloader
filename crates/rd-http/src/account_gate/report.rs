//! What is told of an account's connections: the diagnostics' numbers and the log's line.

use std::time::Instant;

use rd_core::AccountId;
use serde::Serialize;

use super::book::Book;

/// What is known of one account's connections, for the diagnostics: numbers, and the account by
/// its id.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct AccountConnectionsReport {
    pub account_id: AccountId,
    /// The limit learned, if any.
    pub limit: Option<usize>,
    /// The connections of one file, where the hoster limits those.
    pub limit_per_file: Option<usize>,
    pub open: usize,
    pub open_files: usize,
    pub unanswered: usize,
    /// Chunks of started files that wait for a connection.
    pub waiting_chunks: usize,
    /// Queued files that wait for one before they start.
    pub waiting_files: usize,
    pub most_at_once: usize,
    /// Refusals since the service started.
    pub refusals: u64,
    pub seconds_since_refusal: Option<u64>,
    /// How long an ended connection keeps its seat.
    pub settle_milliseconds: u64,
}

impl AccountConnectionsReport {
    pub(super) fn new(account_id: AccountId, book: &Book, now: Instant) -> Self {
        Self {
            account_id,
            limit: book.limit.map(|limit| limit.value),
            limit_per_file: book.per_file,
            open: book.open_total(),
            open_files: book.files_open(),
            unanswered: book.unanswered(),
            waiting_chunks: book.waiting(),
            waiting_files: book.wishes(now),
            most_at_once: book.proven,
            refusals: book.refusals,
            seconds_since_refusal: book.since_refusal(now).map(|ago| ago.as_secs()),
            settle_milliseconds: u64::try_from(book.settle_time().as_millis()).unwrap_or(u64::MAX),
        }
    }
}

/// Said where the diagnostics keep it, whenever the number changes.
pub(super) fn report_limit(account: AccountId, book: &Book) {
    tracing::warn!(
        code = "download.account_limit_learned",
        account_id = %account,
        limit = book.limit.map_or(0, |limit| limit.value),
        limit_per_file = book.per_file.unwrap_or(0),
        open = book.open_total(),
        "the hoster refused one more connection of the account"
    );
}
