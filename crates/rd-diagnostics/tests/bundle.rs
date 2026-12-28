//! The diagnostic bundle is inventoried deterministically and holds no secret (RD-110-02).

use std::io::Read;

use rd_core::{LogLevel, Timestamp};
use rd_db::LogRecord;
use rd_diagnostics::{
    BundleInput, Check, CheckStatus,
    bundle::{self, is_file_name},
    config_scrub::scrub_configuration,
};

fn input() -> BundleInput {
    BundleInput {
        application_version: "1.1.0".to_owned(),
        os: "linux".to_owned(),
        arch: "x86_64".to_owned(),
        plugins: vec![
            ("zippyshare".to_owned(), "0.3.0".to_owned()),
            ("ddownload".to_owned(), "0.3.1".to_owned()),
        ],
        configuration: serde_json::json!({
            "max_active_files": 3,
            "custom_ca_pem": "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----",
            "managed_tools_manifest_url": "https://tools.example/manifest.json?token=sk-live-4242",
            "completion_script": "after.sh",
            "external_url": null,
            "admin_password": "hunter2",
            "nested": { "api_key": "AKIAIOSFODNN7EXAMPLE", "keep": true }
        }),
        checks: vec![
            Check::new(
                "download helpers",
                "yt-dlp",
                CheckStatus::Ok,
                "/usr/bin/yt-dlp (Path)",
            )
            .note("version: 2026.01.01 - compatible"),
            Check::new(
                "Reverse proxy",
                "external URL",
                CheckStatus::Info,
                "not set",
            ),
        ],
        recent_errors: vec![LogRecord {
            id: 7,
            recorded_at: Timestamp::from_ymd_hms(2026, 9, 20, 10, 0, 0).expect("time"),
            level: LogLevel::Error,
            component: "rd_http::engine".to_owned(),
            code: Some("http.status".to_owned()),
            correlation_id: Some("dl-1".to_owned()),
            message: "failed for https://h.example/f?token=[redacted]".to_owned(),
            fields: Default::default(),
        }],
        log_records_total: 1234,
        logging: rd_diagnostics::log_filter::FilterState {
            level: rd_core::ServiceLogLevel::Warn,
            debug: Some(rd_core::LogDebugWindow {
                area: rd_core::LogDebugArea::Usenet,
                plugin_id: None,
                until: Timestamp::from_ymd_hms(2026, 10, 12, 18, 30, 0).expect("time"),
            }),
            rust_log: None,
        },
        notifications: Default::default(),
        queue: Default::default(),
        account_connections: Vec::new(),
        pace: rd_http::PaceReport::default(),
    }
}

fn all_ids(input: &BundleInput) -> Vec<String> {
    bundle::inventory(input)
        .expect("inventory")
        .entries
        .into_iter()
        .map(|entry| entry.id)
        .collect()
}

#[test]
fn the_same_state_gives_the_same_inventory_and_digest() {
    let first = bundle::inventory(&input()).expect("inventory");
    let second = bundle::inventory(&input()).expect("inventory");
    assert_eq!(first, second);
    assert_eq!(
        first
            .entries
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        [
            "versions",
            "configuration",
            "system-checks",
            "doctor",
            "recent-errors",
            "notifications",
            "queue",
            "pace"
        ]
    );
    assert_eq!(first.digest.len(), 64);
    assert!(
        !first.excluded.is_empty(),
        "the preview says what never goes in"
    );

    // A record logged between preview and approval changes a count, never the digest.
    let mut busier = input();
    busier.log_records_total += 1;
    busier.recent_errors.push(busier.recent_errors[0].clone());
    let third = bundle::inventory(&busier).expect("inventory");
    assert_eq!(third.digest, first.digest);
    assert_ne!(third.entries[4].items, first.entries[4].items);
}

#[test]
fn the_same_state_and_clock_give_byte_identical_archives() {
    let now = Timestamp::from_ymd_hms(2026, 9, 20, 12, 30, 0).expect("time");
    let ids = all_ids(&input());
    let first = bundle::build(&input(), &ids, now).expect("bundle");
    let second = bundle::build(&input(), &ids, now).expect("bundle");
    assert_eq!(first.bytes, second.bytes);
    assert_eq!(first.manifest, second.manifest);
    assert_eq!(first.manifest.entries.len(), 8);
    assert!(first.manifest.omitted.is_empty());
    assert_eq!(first.manifest.created_at, "2026-09-20T12:30:00Z");
    assert_eq!(
        bundle::file_name(now),
        "rdownloader-diagnostics-20260920T123000Z.zip"
    );
}

#[test]
fn a_deselected_entry_is_left_out_and_named_in_the_manifest() {
    let now = Timestamp::from_ymd_hms(2026, 9, 20, 12, 30, 0).expect("time");
    let built = bundle::build(&input(), &["versions".to_owned(), "doctor".to_owned()], now)
        .expect("bundle");
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(built.bytes)).expect("zip");
    let mut names: Vec<String> = (0..archive.len())
        .map(|index| {
            archive
                .by_index(index)
                .expect("entry")
                .name()
                .expect("name")
                .into_owned()
        })
        .collect();
    names.sort();
    assert_eq!(names, ["doctor.txt", "manifest.json", "versions.json"]);
    assert_eq!(
        built.manifest.omitted,
        [
            "configuration",
            "system-checks",
            "recent-errors",
            "notifications",
            "queue",
            "pace"
        ]
    );
    let mut manifest = String::new();
    archive
        .by_name("manifest.json")
        .expect("manifest")
        .read_to_string(&mut manifest)
        .expect("read");
    let parsed: rd_diagnostics::Manifest = serde_json::from_str(&manifest).expect("json");
    assert_eq!(parsed, built.manifest);
    assert!(
        bundle::build(&input(), &["everything".to_owned()], now).is_err(),
        "an unknown id refuses rather than producing a different bundle than approved"
    );
}

#[test]
fn no_entry_of_the_archive_carries_a_secret() {
    let now = Timestamp::now();
    let built = bundle::build(&input(), &all_ids(&input()), now).expect("bundle");
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(built.bytes)).expect("zip");
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).expect("entry");
        let mut text = String::new();
        entry.read_to_string(&mut text).expect("read");
        for canary in ["hunter2", "sk-live-4242", "AKIAIOSFODNN7EXAMPLE", "MIIB"] {
            assert!(
                !text.contains(canary),
                "{} carries {canary}: {text}",
                entry.name().expect("name")
            );
        }
    }
}

/// RD-1260-12: the log entry says what the service was logging at, so a reader can tell a
/// quiet log from a quiet service, and names a debug window that was running.
#[test]
fn the_log_entry_names_the_level_and_a_running_debug_window() {
    let built =
        bundle::build(&input(), &["recent-errors".to_owned()], Timestamp::now()).expect("bundle");
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(built.bytes)).expect("zip");
    let mut text = String::new();
    archive
        .by_name("recent-errors.json")
        .expect("entry")
        .read_to_string(&mut text)
        .expect("read");
    let parsed: serde_json::Value = serde_json::from_str(&text).expect("json");
    assert_eq!(parsed["logging"]["level"], "warn");
    assert_eq!(parsed["logging"]["debug"]["area"], "usenet");
    assert_eq!(parsed["logging"]["debug"]["until"], "2026-10-12T18:30:00Z");
    assert!(parsed["logging"]["rust_log"].is_null());
}

#[test]
fn the_configuration_is_scrubbed_by_key_and_by_value() {
    let (scrubbed, replaced) = scrub_configuration(&input().configuration);
    assert_eq!(scrubbed["max_active_files"], 3);
    assert_eq!(scrubbed["completion_script"], "after.sh");
    assert_eq!(scrubbed["custom_ca_pem"], "[present]");
    assert_eq!(scrubbed["admin_password"], "[redacted]");
    assert_eq!(scrubbed["nested"]["api_key"], "[redacted]");
    assert_eq!(scrubbed["nested"]["keep"], true);
    assert_eq!(
        scrubbed["managed_tools_manifest_url"],
        "https://tools.example/[removed]"
    );
    assert_eq!(replaced, ["admin_password", "api_key", "custom_ca_pem"]);
}

#[test]
fn only_a_generated_name_is_a_bundle_file_name() {
    assert!(is_file_name("rdownloader-diagnostics-20260920T123000Z.zip"));
    assert!(!is_file_name("rdownloader-diagnostics-2026092T123000Z.zip"));
    assert!(!is_file_name(
        "../rdownloader-diagnostics-20260920T123000Z.zip"
    ));
    assert!(!is_file_name(
        "rdownloader-diagnostics-20260920T123000Z.zip/.."
    ));
    assert!(!is_file_name("rdownloader.sqlite3"));
}

/// RD-1620-18: a login does not have to sit in a field or a parameter that is named like one.
#[test]
fn an_address_keeps_its_host_and_an_upload_target_its_name() {
    let kept = |field: &str, value: &str| {
        let (scrubbed, _) = scrub_configuration(&serde_json::json!({ field: value }));
        scrubbed[field].as_str().expect("text").to_owned()
    };
    for (field, value, shown) in [
        (
            "torrent_ip_blocklist_url",
            "https://list.example/?list=abc&username=ann&pin=INVENTED1",
            "https://list.example/[removed]",
        ),
        (
            "otlp_endpoint",
            "http://ann:INVENTED1@collector.example:4318/INVENTED1/v1/traces",
            "http://collector.example:4318/[removed]",
        ),
        (
            "dlc_service_endpoint",
            "https://dlc.example/",
            "https://dlc.example/",
        ),
        (
            "upload_remote",
            "nas,secret_access_key=INVENTED1:films",
            "nas:[removed]",
        ),
        ("upload_remote", "gdrive:films", "gdrive:[removed]"),
        (
            "upload_remote",
            "plugin:recording/https://dav.example/INVENTED1",
            "plugin:recording/[removed]",
        ),
        ("clamd_address", "127.0.0.1:3310", "127.0.0.1:3310"),
        ("clamd_address", "localhost:3310", "localhost:3310"),
        ("vendor_directory", "C:\\Tools\\vendor", "C:\\Tools\\vendor"),
    ] {
        assert_eq!(kept(field, value), shown, "{field}");
    }
    let (scrubbed, _) = scrub_configuration(&serde_json::json!({
        "reconnect_ip_check_urls": ["https://ip.example/?key2=INVENTED1"]
    }));
    assert_eq!(
        scrubbed["reconnect_ip_check_urls"][0],
        "https://ip.example/[removed]"
    );
}
