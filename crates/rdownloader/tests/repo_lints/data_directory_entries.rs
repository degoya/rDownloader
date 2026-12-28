//! Somebody decided about every entry of the data directory whether a full backup carries it
//! (RD-1720-05). Found where the program names one, `<data directory>.join(<entry>)`: a file or a
//! folder added later turns this red until it has a line here. Tables and secrets have the same
//! in `rd-db`'s `full_backup_coverage`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::workspace_root;

/// The names a data directory goes by in the sources.
const RECEIVERS: [&str; 4] = ["data_directory", "data_dir", "data", "data_root"];

/// What the program joins to it, and what a full backup does with the entry.
const DECIDED: &[(&str, &str)] = &[
    // Carried.
    ("\"rdownloader.sqlite3\"", "carried: a consistent copy"),
    ("\"rdownloader.sqlite3-wal\"", "in the copy"),
    (
        "\"secrets\"",
        "each value a row names is carried, sealed; the files are of no use elsewhere",
    ),
    ("\"scripts\"", "carried"),
    ("\"passwords.txt\"", "carried"),
    ("\"torrents\"", "carried"),
    ("\"torrent-session\"", "carried"),
    (
        "crate::manifest::PLUGINS_PREFIX",
        "carried: the installed plugins",
    ),
    // Left out: the program makes or fetches it again.
    ("\"plugin-cache\"", "left out: compiled again when missing"),
    (
        "rd_plugin_host::repository::DIRECTORY",
        "left out: fetched again; the repositories are rows",
    ),
    ("TOOLS_DIR_NAME", "left out: fetched again"),
    // Left out: the owner's decision, said in the preview and in the manual.
    ("VENDOR_DIR_NAME", "left out: programs for this machine"),
    // Left out: belongs to this installation at this moment.
    (
        "rd_api::local_control::FILE",
        "left out: the key of the running service",
    ),
    ("FILE", "left out: the key of the running service"),
    ("KEPT_FILE", "left out: a note about this vault"),
    ("UPDATE_DIR", "left out: an update being installed"),
    ("NO_DATABASE", "left out: an update being installed"),
    ("DIRECTORY", "left out: backups from before an update"),
    ("PRE_UPDATE_DIR", "left out: backups from before an update"),
    ("\"pre-update\"", "left out: backups from before an update"),
    (
        "rd_db::pre_migration::DIRECTORY",
        "left out: copies from before a migration",
    ),
    ("STAGING_DIR", "left out: the backup being made"),
    ("STAGED_DIR", "left out: a restore"),
    ("WORK_DIR", "left out: a restore"),
    ("UPLOADS_DIR", "left out: a restore"),
    ("MARKER", "left out: a restore"),
    ("PREVIOUS_DIR", "left out: a restore"),
    ("PREVIOUS_PLUGINS_DIR", "left out: a restore"),
    ("FAILED_DIR", "left out: a restore"),
    // A variable over names that stand above.
    ("live", "the restore's items"),
    ("name", "scripts or the password list"),
    ("folder", "the folders a start makes: torrents, scripts"),
];

/// Crates whose data directory is another one.
const ELSEWHERE: &[&str] = &["rd-capture", "rd-autostart"];

fn rust_files(directory: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            out.push(path);
        }
    }
}

/// The argument of every `.join(…)` on a data directory in `source`. A `format!` is left alone:
/// it names a file after another one.
fn joined(source: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (at, _) in source.match_indices(".join(") {
        let before = source[..at].trim_end().trim_end_matches("()");
        let receiver = before
            .rsplit(|letter: char| !letter.is_ascii_alphanumeric() && letter != '_')
            .next()
            .unwrap_or_default();
        if !RECEIVERS.contains(&receiver) {
            continue;
        }
        let rest = source[at + ".join(".len()..].trim_start();
        let argument = rest.split([')', '(']).next().unwrap_or_default().trim();
        if !argument.starts_with("format!") {
            found.push(argument.trim_start_matches('&').to_owned());
        }
    }
    found
}

#[test]
fn every_entry_of_the_data_directory_is_decided() {
    let crates = workspace_root().join("crates");
    let decided: BTreeSet<&str> = DECIDED.iter().map(|(entry, _)| *entry).collect();
    let mut seen = BTreeSet::new();
    let mut undecided = Vec::new();
    for entry in std::fs::read_dir(&crates).expect("crates").flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if ELSEWHERE.contains(&name.as_str()) {
            continue;
        }
        let mut files = Vec::new();
        rust_files(&entry.path().join("src"), &mut files);
        for file in files {
            // A test's own folder is not the program's.
            let stem = file
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            if stem.ends_with("tests") || stem == "fixture" || stem == "test_support" {
                continue;
            }
            let source = std::fs::read_to_string(&file).expect("source");
            let production = source
                .split("#[cfg(test)]\nmod ")
                .next()
                .unwrap_or_default();
            for argument in joined(production) {
                if decided.contains(argument.as_str()) {
                    seen.insert(argument);
                } else {
                    undecided.push(format!("{}: {argument}", file.display()));
                }
            }
        }
    }
    assert!(
        undecided.is_empty(),
        "does a full backup carry it? Decide in {}:\n{}",
        file!(),
        undecided.join("\n")
    );
    assert!(
        seen.len() > 20,
        "the sources are read differently now: only {seen:?} found"
    );
}

#[test]
fn a_new_entry_is_seen_in_every_way_it_is_written() {
    let source = "let a = data_directory.join(\"new\");\nlayout\n    .data()\n    .join(NEW_DIR);\n\
                  let b = &self.data.join( &name );\nother.join(\"no\"); data.join(format!(\"{x}\"));";
    assert_eq!(joined(source), ["\"new\"", "NEW_DIR", "name"]);
}
