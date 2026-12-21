//! `requests_per_second` on a secret slot (RD-1591-03): read into the registry row, and refused
//! outside 1 to 20.

use super::*;

fn with_rate(rate: &str) -> String {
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
{rate}
"#
    )
}

#[test]
fn a_slot_s_rate_reaches_the_registry_row() {
    let manifest: PluginManifest =
        toml::from_str(&with_rate("requests_per_second = 3")).expect("parse");
    validate_manifest(&manifest).expect("valid");
    let slots = manifest.provider.as_ref().expect("provider").secret_slots();
    assert_eq!(slots[0].requests_per_second, Some(3));
    let unlimited: PluginManifest = toml::from_str(&with_rate("")).expect("parse");
    validate_manifest(&unlimited).expect("valid");
    assert_eq!(
        unlimited
            .provider
            .as_ref()
            .expect("provider")
            .secret_slots()[0]
            .requests_per_second,
        None
    );
}

#[test]
fn a_rate_outside_one_to_twenty_is_refused() {
    for rate in ["0", "21"] {
        let manifest: PluginManifest =
            toml::from_str(&with_rate(&format!("requests_per_second = {rate}"))).expect("parse");
        let error = validate_manifest(&manifest).expect_err("out of range");
        assert!(
            format!("{error}").contains("requests_per_second"),
            "{error}"
        );
    }
}
