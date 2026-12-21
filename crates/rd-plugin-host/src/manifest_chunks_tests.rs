//! `max_chunks_per_file` (RD-1600-09): read into the resolver's metadata, absent by default,
//! and never zero.

use super::*;

fn with_chunks(chunks: &str) -> String {
    format!(
        r#"manifest_version = 3
plugin_type = "resolver"
api_version = "0.12.0"
id = "019d0000-0000-7000-8000-00000000abcd"
name = "Fixture"
version = "1.2.3"
key_id = "fixture-v1"
public_key = "5C0fhOCoSaW9Ucdh1x3lUw05IX8YfNzJcgXkgnwjzeY="
max_concurrent_downloads = 1
{chunks}

[capabilities]
secrets = ["fixture_api_key"]

[capabilities.net_http]
domains = ["example.test", "api.example.test"]

[metadata]
description = "A fixture resolver"
author = "Fixture Author"

[provider]
slug = "fixture"
kind = "hoster"
credentials = "api_key"

[[provider.secrets]]
reference = "fixture_api_key"
domains = ["api.example.test"]
"#
    )
}

#[test]
fn a_chunk_limit_is_read_and_absent_by_default() {
    let limited: PluginManifest =
        toml::from_str(&with_chunks("max_chunks_per_file = 1")).expect("parse");
    validate_manifest(&limited).expect("valid");
    assert_eq!(limited.max_chunks_per_file, Some(1));
    let open: PluginManifest = toml::from_str(&with_chunks("")).expect("parse");
    validate_manifest(&open).expect("valid");
    assert_eq!(open.max_chunks_per_file, None);
}

#[test]
fn a_chunk_limit_of_zero_is_refused() {
    let manifest: PluginManifest =
        toml::from_str(&with_chunks("max_chunks_per_file = 0")).expect("parse");
    let error = validate_manifest(&manifest).expect_err("zero");
    assert!(format!("{error}").contains("chunk limit"), "{error}");
}
