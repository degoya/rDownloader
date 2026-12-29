//! `session_token` in `[provider]` (RD-1730-01): read into the registry row, one plain place in
//! the answer and nothing that could read more.

use super::*;

fn with_provider(line: &str, secret: &str) -> PluginManifest {
    toml::from_str(&format!(
        r#"manifest_version = 3
plugin_type = "resolver"
api_version = "0.12.0"
id = "019d0000-0000-7000-8000-00000000abce"
name = "Fixture"
version = "1.2.3"
key_id = "fixture-v1"
public_key = "5C0fhOCoSaW9Ucdh1x3lUw05IX8YfNzJcgXkgnwjzeY="
max_concurrent_downloads = 1

[capabilities]
secrets = ["fixture_password"]

[capabilities.net_http]
domains = ["example.test"]

[metadata]
description = "A fixture resolver"
author = "Fixture Author"

[provider]
slug = "fixture"
kind = "hoster"
credentials = "username_password"
{secret}
{line}
"#
    ))
    .expect("parse")
}

const SECRET: &str = "secret_reference = \"fixture_password\"\nsecret_domains = [\"example.test\"]";

#[test]
fn the_place_reaches_the_registry_row_and_is_optional() {
    let named = with_provider("session_token = \"response.token\"", SECRET);
    validate_manifest(&named).expect("valid");
    let row = provider_spec_from_manifest(&named).expect("row");
    assert_eq!(row.spec.session_token.as_deref(), Some("response.token"));

    let without = with_provider("", SECRET);
    validate_manifest(&without).expect("valid");
    let row = provider_spec_from_manifest(&without).expect("row");
    assert_eq!(row.spec.session_token, None);
}

#[test]
fn anything_but_plain_names_is_refused() {
    let long = "n".repeat(65);
    for path in [
        "",
        ".",
        "a..b",
        "a.",
        "$.a",
        "a[0]",
        "a.*",
        "a/b",
        "a b",
        "a.b.c.d.e",
        &long,
    ] {
        let manifest = with_provider(&format!("session_token = \"{path}\""), SECRET);
        let error = validate_manifest(&manifest).expect_err(path);
        assert!(format!("{error:#}").contains("session_token"), "{error:#}");
    }
}
