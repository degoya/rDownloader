//! The exported log and the copied entry leave this machine like the diagnostic bundle does, so
//! they lose exactly what it loses (RD-1730-08). Every value below is invented.

use std::collections::BTreeMap;

use rd_core::{LogLevel, Timestamp};
use rd_db::LogRecord;
use rd_diagnostics::{
    log_export::{Bound, Head, MAX_ENTRIES, Selection, entry_texts},
    log_scrub::scrub_records,
};

fn record(id: i64, message: &str, fields: &[(&str, &str)]) -> LogRecord {
    LogRecord {
        id,
        recorded_at: Timestamp::from_ymd_hms(2026, 12, 28, 9, 0, 0).expect("time"),
        level: LogLevel::Warn,
        component: "rd_media::runner".to_owned(),
        code: Some("media.failed".to_owned()),
        correlation_id: Some("dl-7".to_owned()),
        message: message.to_owned(),
        fields: fields
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect::<BTreeMap<_, _>>(),
    }
}

fn head() -> Head {
    Head {
        application_version: "1.73.0".to_owned(),
        created_at: Timestamp::from_ymd_hms(2026, 12, 28, 10, 0, 0).expect("time"),
        filters: vec!["level", "search"],
    }
}

fn render(records: Vec<LogRecord>) -> String {
    let mut selection = Selection::new(MAX_ENTRIES);
    assert!(selection.take(records));
    selection.render(&head())
}

#[test]
fn an_entry_is_a_line_with_its_fields_under_it() {
    let texts = entry_texts(&[record(
        1,
        "transfer failed",
        &[
            ("attempt", "3"),
            ("error", "first line\nsecond line\u{1b}[2J"),
        ],
    )]);
    assert_eq!(
        texts,
        [
            "2026-12-28T09:00:00.000Z WARN rd_media::runner [media.failed] (dl-7) transfer failed\n    \
             attempt: 3\n    error: first line\n        second line [2J"
        ]
    );
}

/// The name logged as a field of one entry, quoted as plain words by another far behind it: the
/// file and the copies lose both, because the entries are redacted together.
#[test]
fn neither_the_file_nor_a_copy_shows_a_name_an_address_or_a_link() {
    let mut records = vec![record(
        9_000,
        "gave up on Sommerfest am See",
        &[
            ("file", "Sommerfest am See.mp4"),
            ("account", "anna-erfunden"),
            ("host", "news.erfunden.example"),
            (
                "error",
                "GET https://cdn.erfunden.example/f?token=geheim-4242 from 192.0.2.17 and [2001:db8::17]:443 to /srv/anna/x",
            ),
        ],
    )];
    records.extend((1..3_000).rev().map(|id| record(id, "queue step", &[])));
    records.push(record(
        0,
        "still waiting for Sommerfest am See, asked by anna-erfunden",
        &[],
    ));
    let copies = entry_texts(&records).join("\n");
    let file = render(records.clone());
    for canary in [
        "Sommerfest",
        "anna",
        "erfunden",
        "geheim-4242",
        "192.0.2.17",
        "2001:db8",
        "/srv",
    ] {
        assert!(!copies.contains(canary), "a copy shows {canary}");
        assert!(!file.contains(canary), "the file shows {canary}");
    }

    // One redaction, not two: what the texts hold is what the bundle's records hold.
    for scrubbed in scrub_records(&records).records {
        assert!(file.contains(&scrubbed.message), "{}", scrubbed.message);
        for value in scrubbed.fields.values() {
            assert!(file.contains(value), "{value}");
        }
    }
}

#[test]
fn the_head_names_the_filters_and_says_nothing_of_a_limit_that_was_not_reached() {
    let file = render(vec![record(1, "a", &[]), record(0, "b", &[])]);
    assert!(
        file.starts_with("rDownloader log export\nVersion: 1.73.0\n"),
        "{file}"
    );
    assert!(file.contains("Entries: 2, newest first"), "{file}");
    assert!(file.contains("Filters set: level, search\n"), "{file}");
    assert!(!file.contains("NOT COMPLETE"), "{file}");
}

#[test]
fn a_reached_limit_is_said_in_the_file() {
    let page = |from: i64| -> Vec<LogRecord> {
        (from..from + 3)
            .rev()
            .map(|id| record(id, "step", &[]))
            .collect()
    };

    // Exactly as many as allowed is complete; one more is not.
    let mut exact = Selection::new(3);
    assert!(exact.take(page(0)));
    assert_eq!(exact.reached(), None);
    assert!(!exact.take(page(3)));
    assert_eq!(exact.reached(), Some(Bound::Entries(3)));
    assert_eq!(exact.len(), 3);
    let file = exact.render(&head());
    assert!(
        file.contains("NOT COMPLETE: the limit of 3 entries was reached"),
        "{file}"
    );
    assert_eq!(file.matches(" WARN ").count(), 3);

    let mut heavy = Selection::bounded(MAX_ENTRIES, 1024 * 1024);
    let large = "x".repeat(600 * 1024);
    assert!(!heavy.take(vec![record(2, &large, &[]), record(1, &large, &[])]));
    assert_eq!(heavy.reached(), Some(Bound::Bytes(1024 * 1024)));
    assert!(
        heavy
            .render(&head())
            .contains("the limit of 1 MiB was reached")
    );
}
