//! What `recent-errors.json` keeps of a log record: an allowlist of fields (RD-1590-15).
//!
//! The log store keeps what the person's own viewer needs, file names and server names
//! included. The bundle goes to somebody else, and its preview promises that file names of
//! downloads, package names and full URLs never go in. A blocklist cannot keep that promise --
//! every new `warn!` with a field nobody listed would break it -- so the bundle turns it round:
//!
//! * a field on [`KEPT_FIELDS`] (ids, codes, states, numbers) keeps its value;
//! * a field on [`TEXT_FIELDS`] (`error`, `reason`, `output`, ...) keeps its value after
//!   `text_scrub::scrub_text`, and so do the message and the correlation id;
//! * a value that is a bare number or a boolean is kept, whatever its field is called: it cannot
//!   name a file or a server;
//! * **every other field keeps its name and loses its value** to [`REMOVED_VALUE`] --
//!   `fields.file`, `fields.subscription`, `fields.host` and whatever a later `warn!` adds.
//!
//! A removed value is also taken out of every text of the same bundle where it recurs, so a
//! file name logged as `file` does not survive inside the `output` beside it.
//!
//! The counts go into the preview, per kind and per removed field, as [`Note`]s.

use std::collections::{BTreeMap, BTreeSet};

use rd_db::LogRecord;

use crate::{
    notes::{self, Note},
    text_scrub::{self, Tally, scrub_text},
};

/// What a removed field's value becomes.
pub const REMOVED_VALUE: &str = "[removed]";

/// Fields whose value is an identifier, a code, a state or a number the program chose.
pub const KEPT_FIELDS: &[&str] = &[
    "account_id",
    "action",
    "area",
    "attempt",
    "attempts",
    "batch_id",
    "bytes",
    "candidate_id",
    "code",
    "correlation_id",
    "count",
    "depth",
    "download_id",
    "duration_ms",
    "elapsed_ms",
    "event",
    "exit_code",
    "id",
    "import_id",
    "job_id",
    "kind",
    "level",
    "limit",
    "outcome",
    "package_id",
    "plugin",
    "plugin_id",
    "protocol",
    "provider",
    "remote_job",
    "repository_id",
    "request_id",
    "retry_in_seconds",
    "scheme",
    "seconds",
    "setting",
    "signal",
    "stage",
    "state",
    "status",
    "step",
    "subscription_id",
    "table",
    "target_version",
    "task",
    "trace_id",
    // Traffic used in bytes, beside `bytes` left in an account traffic snapshot (RD-1600-05).
    "used_bytes",
    "version",
];

/// Free-text fields: kept, after the value-level scrubbing.
pub const TEXT_FIELDS: &[&str] = &[
    "cause",
    "cleanup_error",
    "detail",
    "error",
    "excerpt",
    "failure",
    "message",
    "output",
    "problem",
    "reason",
    "stderr",
    "stdout",
    "why",
];

/// Shortest removed value that is also looked for in the texts; shorter ones are too likely to
/// be an ordinary word.
const MIN_ECHO_LENGTH: usize = 4;
/// A removed value in plain lower-case letters shorter than this is taken for a word the
/// program chose (`intake`, `source`) and not chased through the texts, where it would wipe
/// the same word out of every message.
const PLAIN_WORD_LENGTH: usize = 8;

fn worth_chasing(candidate: &str) -> bool {
    let length = candidate.chars().count();
    let plain_word = candidate
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte == b'_');
    length >= MIN_ECHO_LENGTH && !(plain_word && length < PLAIN_WORD_LENGTH)
}

/// The records as the bundle writes them, and what was taken out of them.
#[derive(Debug, Default)]
pub struct ScrubbedLogs {
    pub records: Vec<LogRecord>,
    /// Removed field name to how many values it lost.
    pub removed_fields: BTreeMap<String, u64>,
    /// Kind (see `text_scrub`) to how many values the texts lost.
    pub values: BTreeMap<String, u64>,
}

fn is_scalar(value: &str) -> bool {
    let value = value.trim();
    value == "true" || value == "false" || value.parse::<f64>().is_ok_and(f64::is_finite)
}

fn is_kept(name: &str, value: &str) -> bool {
    KEPT_FIELDS.contains(&name) || TEXT_FIELDS.contains(&name) || is_scalar(value)
}

/// The values the removed fields of all records hold, with their placeholder: whole, without
/// the quotes a `Debug` rendering adds, as a base name and as a stem. Longest first, so a stem
/// never cuts into its own file name.
fn known_values(records: &[LogRecord]) -> Vec<(String, String)> {
    let mut found: BTreeSet<(String, String)> = BTreeSet::new();
    for record in records {
        for (name, value) in &record.fields {
            if is_kept(name, value) {
                continue;
            }
            let placeholder = format!("[{name}]");
            let unquoted = value.trim().trim_matches('"').replace("\\\\", "\\");
            let base = unquoted
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(&unquoted)
                .to_owned();
            let stem = base
                .rsplit_once('.')
                .map_or_else(|| base.clone(), |(stem, _)| stem.to_owned());
            for candidate in [value.trim().to_owned(), unquoted.clone(), base, stem] {
                if worth_chasing(&candidate) {
                    found.insert((candidate, placeholder.clone()));
                }
            }
        }
    }
    let mut known: Vec<(String, String)> = found.into_iter().collect();
    known.sort_by(|left, right| right.0.len().cmp(&left.0.len()).then(left.cmp(right)));
    known.dedup_by(|later, earlier| later.0 == earlier.0);
    known
}

/// The records with the allowlist applied; see the module documentation.
#[must_use]
pub fn scrub_records(records: &[LogRecord]) -> ScrubbedLogs {
    let known = known_values(records);
    let mut tally = Tally::new();
    let mut removed_fields: BTreeMap<String, u64> = BTreeMap::new();
    let scrubbed = records
        .iter()
        .map(|record| {
            let mut clean = record.clone();
            clean.message = scrub_text(&record.message, &known, &mut tally);
            clean.correlation_id = record
                .correlation_id
                .as_deref()
                .map(|value| scrub_text(value, &known, &mut tally));
            clean.fields = record
                .fields
                .iter()
                .map(|(name, value)| {
                    let kept = if is_kept(name, value) {
                        scrub_text(value, &known, &mut tally)
                    } else {
                        *removed_fields.entry(name.clone()).or_default() += 1;
                        REMOVED_VALUE.to_owned()
                    };
                    (name.clone(), kept)
                })
                .collect();
            clean
        })
        .collect();
    ScrubbedLogs {
        records: scrubbed,
        removed_fields,
        values: tally
            .into_iter()
            .map(|(kind, count)| (kind.to_owned(), count))
            .collect(),
    }
}

/// The preview's per-file counts: one note per removed field, then one per kind of value.
#[must_use]
pub fn removal_notes(scrubbed: &ScrubbedLogs) -> Vec<Note> {
    let fields = scrubbed.removed_fields.iter().map(|(field, count)| {
        Note::with(
            notes::REMOVED_FIELD,
            [
                (notes::FIELD_PARAMETER.to_owned(), field.clone()),
                (notes::COUNT_PARAMETER.to_owned(), count.to_string()),
            ]
            .into_iter()
            .collect(),
        )
    });
    let values = text_scrub::KINDS.iter().filter_map(|kind| {
        let count = scrubbed.values.get(*kind)?;
        Some(Note::with(
            &format!("{}{kind}", notes::REMOVED_VALUE_PREFIX),
            [(notes::COUNT_PARAMETER.to_owned(), count.to_string())]
                .into_iter()
                .collect(),
        ))
    });
    fields.chain(values).collect()
}
