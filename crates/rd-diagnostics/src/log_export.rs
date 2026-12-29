//! The log as text for somebody else: the exported file and the copied entry (RD-1730-08).
//!
//! Both leave this machine the way the diagnostic bundle does, so both go through the bundle's
//! own redaction, [`crate::log_scrub::scrub_records`]. The functions here take the records as
//! stored and scrub them themselves; nothing renders a record that was not scrubbed.
//!
//! The file has every matching entry on its own, also where the viewer draws equal messages as
//! one group: the times and the fields of the single entries are what a reader compares.
//!
//! An export is bounded twice, by entries and by the size of their texts, because the scrubbing
//! looks for the removed values of all entries in the texts of all entries and therefore holds
//! them together. When a bound is reached the file says so in its head.

use rd_core::{SecondsFormat, Timestamp};
use rd_db::LogRecord;

use crate::log_scrub::scrub_records;

/// Entries one export holds at most: the newest.
pub const MAX_ENTRIES: u32 = 10_000;
/// Bytes the texts of one export's entries hold at most, as stored.
pub const MAX_BYTES: usize = 16 * 1024 * 1024;

/// The bound an export ran into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bound {
    Entries(u32),
    Bytes(usize),
}

/// What the head of the file says besides the entries.
#[derive(Clone, Debug)]
pub struct Head {
    pub application_version: String,
    pub created_at: Timestamp,
    /// The names of the filters that were set, never their values: a search text is typed by a
    /// person and may be the very name the entries lose.
    pub filters: Vec<&'static str>,
}

/// The entries of one export, collected page by page, newest first.
#[derive(Debug)]
pub struct Selection {
    records: Vec<LogRecord>,
    bytes: usize,
    max_entries: u32,
    max_bytes: usize,
    reached: Option<Bound>,
}

impl Selection {
    /// An empty selection that takes at most `max_entries`, never more than [`MAX_ENTRIES`].
    #[must_use]
    pub fn new(max_entries: u32) -> Self {
        Self::bounded(max_entries.min(MAX_ENTRIES), MAX_BYTES)
    }

    /// The same with a size bound of its own, for tests.
    #[must_use]
    pub fn bounded(max_entries: u32, max_bytes: usize) -> Self {
        Self {
            records: Vec::new(),
            bytes: 0,
            max_entries,
            max_bytes,
            reached: None,
        }
    }

    /// Takes the next older page; `false` once a bound is reached and nothing more fits.
    pub fn take(&mut self, page: Vec<LogRecord>) -> bool {
        for record in page {
            if self.records.len() >= self.max_entries as usize {
                self.reached = Some(Bound::Entries(self.max_entries));
                return false;
            }
            let size = size_of_texts(&record);
            if self.bytes + size > self.max_bytes {
                self.reached = Some(Bound::Bytes(self.max_bytes));
                return false;
            }
            self.bytes += size;
            self.records.push(record);
        }
        true
    }

    /// How many entries were taken.
    #[must_use]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// The bound that cut the selection off, when one did.
    #[must_use]
    pub fn reached(&self) -> Option<Bound> {
        self.reached
    }

    /// The file: a head in English, then every entry, redacted.
    #[must_use]
    pub fn render(&self, head: &Head) -> String {
        let mut out = head_text(head, self.records.len(), self.reached);
        for entry in entry_texts(&self.records) {
            out.push_str(&entry);
            out.push('\n');
        }
        out
    }
}

fn size_of_texts(record: &LogRecord) -> usize {
    record.component.len()
        + record.message.len()
        + record.code.as_ref().map_or(0, String::len)
        + record.correlation_id.as_ref().map_or(0, String::len)
        + record
            .fields
            .iter()
            .map(|(name, value)| name.len() + value.len())
            .sum::<usize>()
}

fn head_text(head: &Head, entries: usize, reached: Option<Bound>) -> String {
    let filters = if head.filters.is_empty() {
        "none".to_owned()
    } else {
        head.filters.join(", ")
    };
    let mut out = format!(
        "rDownloader log export\n\
         Version: {}\n\
         Created: {}\n\
         Entries: {entries}, newest first, times in UTC\n\
         Filters set: {filters}\n\
         Redacted like the diagnostic bundle: credentials, file, server and account names, \
         addresses, links and paths. A title written as plain words can remain.\n",
        head.application_version,
        head.created_at.to_rfc3339_opts(SecondsFormat::Secs, true),
    );
    if let Some(bound) = reached {
        let limit = match bound {
            Bound::Entries(entries) => format!("{entries} entries"),
            Bound::Bytes(bytes) => format!("{} MiB", bytes / (1024 * 1024)),
        };
        out.push_str(&format!(
            "NOT COMPLETE: the limit of {limit} was reached; older matching entries are missing. \
             Set a narrower filter to get them.\n"
        ));
    }
    out.push('\n');
    out
}

/// Each record as text, redacted together the way the bundle redacts its records: a value
/// removed from a field of one is taken out of the texts of all.
#[must_use]
pub fn entry_texts(records: &[LogRecord]) -> Vec<String> {
    scrub_records(records)
        .records
        .iter()
        .map(render_scrubbed)
        .collect()
}

/// One scrubbed record: a line, and a line per field under it. Private, so no caller can pass
/// a record that was not scrubbed.
fn render_scrubbed(record: &LogRecord) -> String {
    let mut out = format!(
        "{} {} {}",
        record
            .recorded_at
            .to_rfc3339_opts(SecondsFormat::Millis, true),
        record.level.as_str().to_ascii_uppercase(),
        record.component,
    );
    if let Some(code) = &record.code {
        out.push_str(&format!(" [{}]", indented(code)));
    }
    if let Some(correlation) = &record.correlation_id {
        out.push_str(&format!(" ({})", indented(correlation)));
    }
    out.push(' ');
    out.push_str(&indented(&record.message));
    for (name, value) in &record.fields {
        out.push_str(&format!("\n    {name}: {}", indented(value)));
    }
    out
}

/// A text whose further lines stand under the first, so none can pass for an entry of its own;
/// other control characters, which a terminal would act on, become spaces.
fn indented(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        if !out.is_empty() {
            out.push_str("\n        ");
        }
        out.extend(line.chars().map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        }));
    }
    out
}
