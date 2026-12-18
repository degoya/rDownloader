//! `recent-errors.json` keeps the promise of the bundle's preview (RD-1590-15): no file names,
//! subscription or server names, Usenet message ids, indexer URLs or paths, whatever field or
//! text of a log record carried them -- and the preview counts what was taken out.
//!
//! Every value below is invented. The shapes follow what the capture layer stores: the yt-dlp
//! runner's warning with `file` and `output`, a subscription's indexer search, a Usenet fetch
//! with `host`, `reason` and `error`, a move between paths.

use std::{collections::BTreeMap, io::Read};

use rd_core::{LogLevel, Timestamp};
use rd_db::LogRecord;
use rd_diagnostics::{
    BundleInput, bundle,
    log_scrub::{REMOVED_VALUE, scrub_records},
    notes,
};

fn record(id: i64, component: &str, message: &str, fields: &[(&str, &str)]) -> LogRecord {
    LogRecord {
        id,
        recorded_at: Timestamp::from_ymd_hms(2026, 12, 18, 9, 0, 0).expect("time"),
        level: LogLevel::Warn,
        component: component.to_owned(),
        code: None,
        correlation_id: Some(format!("dl-{id}")),
        message: message.to_owned(),
        fields: fields
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect::<BTreeMap<_, _>>(),
    }
}

fn records() -> Vec<LogRecord> {
    vec![
        record(
            1,
            "rd_media::runner",
            "yt-dlp reported warnings",
            &[
                ("download_id", "41"),
                ("file", "Sommerfest am See 2026.mp4"),
                (
                    "output",
                    "WARNING: [youtube] Xq9fakeId01: falling back to generic\n\
                     [download] Destination: /srv/media/Sommerfest am See 2026.mp4\n\
                     [download] Sommerfest am See 2026.mp4 has already been downloaded",
                ),
            ],
        ),
        record(
            2,
            "rd_media::runner",
            "yt-dlp reported warnings",
            &[
                ("download_id", "42"),
                (
                    "output",
                    "[Merger] Merging formats into \"Kochkurs Folge 3.mkv\"\n\
                     [download] Destination: Bastelanleitung Teil 2.webm",
                ),
            ],
        ),
        record(
            3,
            "rd_subscription::poll",
            "indexer search failed",
            &[
                ("subscription", "Lieblingsserie Staffel 4"),
                ("subscription_id", "7"),
                (
                    "error",
                    "GET https://indexer.example/api?t=search&q=Lieblingsserie+S04&apikey=[redacted] returned 503",
                ),
            ],
        ),
        record(
            4,
            "rd_usenet::fetch",
            "article missing",
            &[
                ("host", "news.provider-erfunden.example"),
                ("attempt", "3"),
                ("package_id", "12"),
                (
                    "reason",
                    "430 no such article <part1of12.AbCdEf@powerpost.erfunden>",
                ),
                (
                    "error",
                    "article xyz123@ngPost.invalid not found on news.provider-erfunden.example:563",
                ),
            ],
        ),
        record(
            5,
            "rd_usenet::connection",
            "connection to news.erfunden.net:563 refused by 192.0.2.17",
            &[("segments", "12"), ("title", "Mein Urlaubsvideo")],
        ),
        record(
            6,
            "rd_files::staging",
            "could not move C:\\Users\\Anna\\Videos\\urlaub.mp4 to /mnt/nas/filme",
            &[("path", "/home/anna/Downloads/Geheim/clip.mkv")],
        ),
    ]
}

/// Every invented name, id, host and path above: none may reach the bundle.
const CANARIES: &[&str] = &[
    "Sommerfest",
    "Xq9fakeId01",
    "/srv/media",
    "Kochkurs",
    "Bastelanleitung",
    "Lieblingsserie",
    "indexer.example",
    "apikey",
    "S04",
    "part1of12",
    "powerpost",
    "xyz123",
    "ngPost",
    "provider-erfunden",
    "erfunden.net",
    "192.0.2.17",
    "Urlaubsvideo",
    "Anna",
    "anna",
    "urlaub",
    "Geheim",
    "/mnt/nas",
];

fn assert_no_canary(text: &str, place: &str) {
    for canary in CANARIES {
        assert!(
            !text.contains(canary),
            "{place} still carries {canary}: {text}"
        );
    }
}

#[test]
fn no_invented_name_survives_in_any_field_or_text() {
    let scrubbed = scrub_records(&records());
    let rendered = serde_json::to_string(&scrubbed.records).expect("json");
    assert_no_canary(&rendered, "the scrubbed records");
}

#[test]
fn fields_outside_the_allowlist_keep_their_name_and_lose_their_value() {
    let scrubbed = scrub_records(&records());
    let by_id = |id: i64| {
        scrubbed
            .records
            .iter()
            .find(|record| record.id == id)
            .expect("record")
    };
    assert_eq!(by_id(1).fields["file"], REMOVED_VALUE);
    assert_eq!(by_id(3).fields["subscription"], REMOVED_VALUE);
    assert_eq!(by_id(4).fields["host"], REMOVED_VALUE);
    assert_eq!(by_id(5).fields["title"], REMOVED_VALUE);
    assert_eq!(by_id(6).fields["path"], REMOVED_VALUE);

    // Ids, counts and states stay: they are what a diagnosis correlates by.
    assert_eq!(by_id(1).fields["download_id"], "41");
    assert_eq!(by_id(3).fields["subscription_id"], "7");
    assert_eq!(by_id(4).fields["attempt"], "3");
    assert_eq!(by_id(4).fields["package_id"], "12");
    // A bare number cannot name a file or a server, whatever its field is called.
    assert_eq!(by_id(5).fields["segments"], "12");
    assert_eq!(by_id(1).message, "yt-dlp reported warnings");
    assert_eq!(by_id(1).component, "rd_media::runner");
    assert_eq!(by_id(1).correlation_id.as_deref(), Some("dl-1"));

    let removed: Vec<(&str, u64)> = scrubbed
        .removed_fields
        .iter()
        .map(|(field, count)| (field.as_str(), *count))
        .collect();
    assert_eq!(
        removed,
        [
            ("file", 1),
            ("host", 1),
            ("path", 1),
            ("subscription", 1),
            ("title", 1)
        ]
    );
}

#[test]
fn free_texts_lose_message_ids_urls_paths_files_hosts_and_media_ids() {
    let scrubbed = scrub_records(&records());
    let by_id = |id: i64| {
        scrubbed
            .records
            .iter()
            .find(|record| record.id == id)
            .expect("record")
    };
    let output = &by_id(1).fields["output"];
    assert!(output.contains("[youtube] [media-id]:"), "{output}");
    assert!(output.contains("Destination: [file]"), "{output}");
    assert!(
        output.contains("[file] has already been downloaded"),
        "{output}"
    );
    let merged = &by_id(2).fields["output"];
    assert!(merged.contains("into \"[file]\""), "{merged}");
    assert!(merged.contains("Destination: [file]"), "{merged}");

    let search = &by_id(3).fields["error"];
    assert!(search.starts_with("GET https://[url]"), "{search}");
    assert!(search.ends_with("returned 503"), "{search}");

    assert_eq!(
        by_id(4).fields["reason"],
        "430 no such article <[message-id]>"
    );
    assert_eq!(
        by_id(4).fields["error"],
        "article [message-id] not found on [host]:563"
    );
    assert_eq!(by_id(5).message, "connection to [host] refused by [host]");
    assert_eq!(by_id(6).message, "could not move [path] to [path]");

    for kind in [
        "echo",
        "message_id",
        "url",
        "path",
        "file",
        "host",
        "media_id",
    ] {
        assert!(
            scrubbed.values.get(kind).is_some_and(|count| *count > 0),
            "nothing counted as {kind}: {:?}",
            scrubbed.values
        );
    }
    assert_eq!(scrubbed.values["message_id"], 2);
    assert_eq!(scrubbed.values["url"], 1);
    assert_eq!(scrubbed.values["media_id"], 1);
}

#[test]
fn a_text_with_nothing_to_hide_is_left_as_it_is() {
    let plain =
        "GET /api/v1/queue failed in rd_http::engine with http.status after 1.58.0, e.g. retry";
    let scrubbed = scrub_records(&[record(9, "rd_http::engine", plain, &[("kind", "timeout")])]);
    assert_eq!(scrubbed.records[0].message, plain);
    assert_eq!(scrubbed.records[0].fields["kind"], "timeout");
    assert!(scrubbed.values.is_empty(), "{:?}", scrubbed.values);
    assert!(scrubbed.removed_fields.is_empty());
}

fn input() -> BundleInput {
    BundleInput {
        application_version: "1.59.0".to_owned(),
        recent_errors: records(),
        log_records_total: 6,
        ..BundleInput::default()
    }
}

fn note_params(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

#[test]
fn the_preview_counts_per_file_what_was_removed() {
    let inventory = bundle::inventory(&input()).expect("inventory");
    let entry = inventory
        .entries
        .iter()
        .find(|entry| entry.id == "recent-errors")
        .expect("recent-errors");
    let codes: Vec<&str> = entry
        .redactions
        .iter()
        .map(|note| note.code.as_str())
        .collect();
    for note in &entry.redactions {
        assert!(
            notes::ALL_CODES.contains(&note.code.as_str()),
            "{}",
            note.code
        );
        assert_ne!(
            note.text, note.code,
            "{} has no English rendering",
            note.code
        );
    }
    // The rules first, then what they took out of this file.
    assert!(codes.contains(&"diagnostics.bundle.redaction.log_allowlist"));
    assert!(codes.contains(&"diagnostics.bundle.redaction.log_free_text"));
    let file = entry
        .redactions
        .iter()
        .find(|note| {
            note.code == notes::REMOVED_FIELD
                && note.params.get(notes::FIELD_PARAMETER).map(String::as_str) == Some("file")
        })
        .expect("the removed file field is counted");
    assert_eq!(
        file.params,
        note_params(&[
            (notes::FIELD_PARAMETER, "file"),
            (notes::COUNT_PARAMETER, "1")
        ])
    );
    for field in ["host", "subscription", "path", "title"] {
        assert!(
            entry
                .redactions
                .iter()
                .any(|note| note.code == notes::REMOVED_FIELD
                    && note.params.get(notes::FIELD_PARAMETER).map(String::as_str) == Some(field)),
            "{field} is not counted"
        );
    }
    let message_ids = entry
        .redactions
        .iter()
        .find(|note| note.code == "diagnostics.bundle.removed.message_id")
        .expect("message ids are counted");
    assert_eq!(
        message_ids.params,
        note_params(&[(notes::COUNT_PARAMETER, "2")])
    );
    for kind in ["url", "path", "file", "host", "media_id", "echo"] {
        let code = format!("{}{kind}", notes::REMOVED_VALUE_PREFIX);
        assert!(codes.contains(&code.as_str()), "{kind} is not counted");
    }

    // Nothing to remove, nothing counted -- and the approval's digest does not move either way.
    let quiet = bundle::inventory(&BundleInput::default()).expect("inventory");
    let quiet_entry = quiet
        .entries
        .iter()
        .find(|entry| entry.id == "recent-errors")
        .expect("recent-errors");
    assert!(
        quiet_entry
            .redactions
            .iter()
            .all(|note| !note.code.starts_with(notes::REMOVED_VALUE_PREFIX))
    );
    assert_eq!(quiet.digest, inventory.digest);
}

#[test]
fn the_archive_carries_the_scrubbed_records_and_the_manifest_the_counts() {
    let built = bundle::build(
        &input(),
        &["recent-errors".to_owned()],
        Timestamp::from_ymd_hms(2026, 12, 18, 10, 0, 0).expect("time"),
    )
    .expect("bundle");
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(built.bytes)).expect("zip");
    for name in ["recent-errors.json", "manifest.json"] {
        let mut text = String::new();
        archive
            .by_name(name)
            .expect("entry")
            .read_to_string(&mut text)
            .expect("read");
        assert_no_canary(&text, name);
    }
    let removed_file = format!(
        "recent-errors.json: {}",
        notes::english(
            notes::REMOVED_FIELD,
            &note_params(&[
                (notes::FIELD_PARAMETER, "file"),
                (notes::COUNT_PARAMETER, "1")
            ])
        )
    );
    assert!(
        built.manifest.redactions.contains(&removed_file),
        "{:?}",
        built.manifest.redactions
    );
}
