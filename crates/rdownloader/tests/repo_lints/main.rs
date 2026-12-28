//! The repository's own rules, read off its files: English-only Rust sources, the address forms of
//! the plugin catalogues, plugin paths read at run time, the `no-components` profile, plugin crate
//! versions and licences, the notifications' catalogues against the code that says their sentences,
//! at most 500 lines per Rust source, the area graph of the eight HTTP crates, the release chain's
//! set of tests that read the version, `unsafe` code in `rd-win32` only, the HTTP crates' loops
//! waiting only in their helper, no checked query macro of sqlx.
//!
//! One test binary, each rule a module of it (RD-1120-08): every one was a binary of its own that
//! linked for a test reading a few files.

use std::path::{Path, PathBuf};

use serde_json::Value;

mod background_loops;
mod data_directory_entries;
mod file_length;
mod flush_before_sync;
mod french_spanish_address;
mod german_address;
mod http_area_graph;
mod no_components_profile;
mod no_german;
mod no_query_macros;
mod notification_texts;
mod plugin_crate_versions;
mod plugin_licences;
mod plugin_paths_at_run_time;
mod rest_extractors;
mod unsafe_only_in_win32;
mod version_tests;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("workspace root")
}

/// Every string of a catalogue document, with its dotted key path.
fn strings(value: &Value, path: &str, out: &mut Vec<(String, String)>) {
    match value {
        Value::String(text) => out.push((path.to_owned(), text.clone())),
        Value::Object(map) => {
            for (key, child) in map {
                let child_path = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                strings(child, &child_path, out);
            }
        }
        _ => {}
    }
}
