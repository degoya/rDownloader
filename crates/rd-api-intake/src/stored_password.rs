//! What the answers of the intake say of a stored archive password (RD-1640-03): who may not work
//! the queue reads whether one is set, as the package lists answer it.
//!
//! An intake answers with rows it did not necessarily create: an NZB that is here already comes
//! back as the import it has, and an indexer's document brings a password of its own.

use axum::Extension;
use rd_api_core::auth::{Granted, caller_reads_archive_passwords};
use rd_core::{CollectorPackage, NzbImport};

/// A row that carries its archive password beside `has_password`.
pub(crate) trait StoredPassword {
    fn password(&mut self) -> &mut Option<String>;
}

impl StoredPassword for NzbImport {
    fn password(&mut self) -> &mut Option<String> {
        &mut self.password
    }
}

impl StoredPassword for CollectorPackage {
    fn password(&mut self) -> &mut Option<String> {
        &mut self.password
    }
}

/// Whether the caller of a handler is told the passwords in its answer.
#[derive(Clone, Copy)]
pub(crate) struct Told(bool);

impl Told {
    pub(crate) fn to(granted: Option<Extension<Granted>>) -> Self {
        Self(caller_reads_archive_passwords(granted))
    }

    /// Leaves the password out of every row unless this caller is told it.
    pub(crate) fn apply<T: StoredPassword>(self, rows: &mut [T]) {
        if !self.0 {
            for row in rows {
                *row.password() = None;
            }
        }
    }
}
