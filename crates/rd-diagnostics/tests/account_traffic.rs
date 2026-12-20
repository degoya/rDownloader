//! The account traffic snapshots beside the warnings in `recent-errors.json` (RD-1591-05): each
//! record once, newest first, and every value of a snapshot kept by the field allowlist.

use std::collections::BTreeMap;

use rd_core::{LogLevel, Timestamp};
use rd_db::LogRecord;
use rd_diagnostics::{bundle, log_scrub::scrub_records};

fn record(id: i64, level: LogLevel, code: Option<&str>, fields: &[(&str, &str)]) -> LogRecord {
    LogRecord {
        id,
        recorded_at: Timestamp::from_ymd_hms(2026, 12, 20, 9, 0, 0).expect("time"),
        level,
        component: "rd_scheduler::package_traffic".to_owned(),
        code: code.map(str::to_owned),
        correlation_id: None,
        message: "account traffic left".to_owned(),
        fields: fields
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect::<BTreeMap<_, _>>(),
    }
}

const SNAPSHOT: &[(&str, &str)] = &[
    ("account_id", "019d4b7a-0000-7000-8000-000000000001"),
    ("package_id", "019d4b7a-0000-7000-8000-000000000002"),
    ("stage", "package_end"),
    ("bytes", "209715200000"),
];

#[test]
fn snapshots_join_the_warnings_newest_first_and_each_once() {
    let mut records = vec![
        record(9, LogLevel::Warn, None, &[]),
        record(3, LogLevel::Error, None, &[]),
    ];
    let traffic = vec![
        record(
            7,
            LogLevel::Info,
            Some("scheduler.account_traffic"),
            SNAPSHOT,
        ),
        record(9, LogLevel::Warn, None, &[]),
        record(
            1,
            LogLevel::Info,
            Some("scheduler.account_traffic"),
            SNAPSHOT,
        ),
    ];
    bundle::merge_newest_first(&mut records, traffic);
    let ids: Vec<i64> = records.iter().map(|record| record.id).collect();
    assert_eq!(ids, [9, 7, 3, 1]);
}

#[test]
fn a_snapshot_keeps_every_value_through_the_allowlist() {
    let snapshot = record(
        7,
        LogLevel::Info,
        Some("scheduler.account_traffic"),
        SNAPSHOT,
    );
    let scrubbed = scrub_records(std::slice::from_ref(&snapshot));
    assert_eq!(scrubbed.records[0].fields, snapshot.fields);
    assert!(
        scrubbed.removed_fields.is_empty(),
        "{:?}",
        scrubbed.removed_fields
    );
}
