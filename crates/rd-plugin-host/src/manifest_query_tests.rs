//! `transfer_auth = "query"` with `transfer_query` (RD-1630-08): what it needs, and what is
//! refused instead of guessed at.

use rd_provider_registry::TransferAuth;

use super::*;

const NAMES: &str = r#"transfer_query = { username = "userid", secret = "apikey" }"#;
const SLOT: &str = r#"secret_reference = "fixture_api_key"
secret_domains = ["api.example.test"]"#;

/// A multihoster manifest whose `[provider]` table ends in `provider`.
fn manifest(provider: &str) -> String {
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
secrets = ["fixture_api_key", "fixture_other"]

[capabilities.net_http]
domains = ["api.example.test", "*.example.test"]

[metadata]
description = "A fixture resolver"
author = "Fixture Author"

[provider]
slug = "fixture"
kind = "hoster"
{provider}
"#
    )
}

fn parse(provider: &str) -> Result<PluginManifest> {
    let manifest: PluginManifest = toml::from_str(&manifest(provider))?;
    validate_manifest(&manifest)?;
    Ok(manifest)
}

fn with(credentials: &str, rest: &str) -> String {
    format!("credentials = \"{credentials}\"\nusername_required = true\n{rest}")
}

#[test]
fn the_parameter_names_reach_the_registry_row() {
    for credentials in ["api_key", "username_password"] {
        let manifest = parse(&with(
            credentials,
            &format!("{SLOT}\ntransfer_auth = \"query\"\n{NAMES}"),
        ))
        .expect("valid manifest");
        let row = provider_spec_from_manifest(&manifest)
            .expect("a provider row")
            .spec;
        assert_eq!(
            row.transfer_auth,
            TransferAuth::Query {
                username: "userid".to_owned(),
                secret: "apikey".to_owned(),
            }
        );
    }
}

/// The names belong to `"query"` and to nothing else.
#[test]
fn the_names_and_the_value_need_each_other() {
    for rest in [
        format!("{SLOT}\ntransfer_auth = \"query\""),
        format!("{SLOT}\ntransfer_auth = \"basic\"\n{NAMES}"),
        format!("{SLOT}\ntransfer_auth = \"none\"\n{NAMES}"),
        format!("{SLOT}\n{NAMES}"),
    ] {
        assert!(parse(&with("api_key", &rest)).is_err(), "{rest}");
    }
}

/// Two values the person entered, going to exact hosts, or nothing.
#[test]
fn it_needs_a_user_name_and_one_typed_secret_with_exact_hosts() {
    let query = format!("transfer_auth = \"query\"\n{NAMES}");
    // No user name to send as the first parameter.
    assert!(
        parse(&format!("credentials = \"api_key\"\n{SLOT}\n{query}")).is_err(),
        "username_required is missing"
    );
    // A kind whose secret is not that credential.
    for credentials in ["api_key_or_cookies", "cookies", "oauth", "none"] {
        assert!(
            parse(&with(credentials, &format!("{SLOT}\n{query}"))).is_err(),
            "{credentials}"
        );
    }
    let slot = |extra: &str| {
        format!(
            "{query}\n\n[[provider.secrets]]\nreference = \"fixture_api_key\"\n\
             domains = [\"api.example.test\"]\n{extra}"
        )
    };
    parse(&with("api_key", &slot(""))).expect("the long spelling of the one slot");
    for rest in [
        // No slot, no hosts, a pattern instead of a host, a slot nobody types, two slots.
        query.clone(),
        format!("secret_reference = \"fixture_api_key\"\n{query}"),
        format!(
            "secret_reference = \"fixture_api_key\"\nsecret_domains = [\"*.example.test\"]\n{query}"
        ),
        slot("filled_by = \"flow\""),
        slot(
            "\n[[provider.secrets]]\nreference = \"fixture_other\"\ndomains = [\"api.example.test\"]",
        ),
    ] {
        assert!(parse(&with("api_key", &rest)).is_err(), "{rest}");
    }
}

/// Parameter names are written into an address, so they are plain, and they tell the two
/// values apart.
#[test]
fn the_names_are_plain_and_different() {
    let named = |username: &str, secret: &str| {
        parse(&with(
            "api_key",
            &format!(
                "{SLOT}\ntransfer_auth = \"query\"\n\
                 transfer_query = {{ username = \"{username}\", secret = \"{secret}\" }}"
            ),
        ))
    };
    named("user-id", "api_key").expect("letters, digits, `_` and `-`");
    let long = "a".repeat(65);
    for (username, secret) in [
        ("", "apikey"),
        ("userid", ""),
        ("user id", "apikey"),
        ("userid", "api&key"),
        ("userid", "api=key"),
        ("userid", "api%6Bey"),
        ("userid", "schl\u{fc}ssel"),
        (long.as_str(), "apikey"),
        ("key", "key"),
        ("key", "KEY"),
    ] {
        assert!(named(username, secret).is_err(), "{username:?} {secret:?}");
    }
    // A misspelt or additional entry is not silently dropped.
    for table in [
        r#"{ username = "userid" }"#,
        r#"{ username = "userid", secret = "apikey", token = "t" }"#,
    ] {
        let rest = format!("{SLOT}\ntransfer_auth = \"query\"\ntransfer_query = {table}");
        assert!(parse(&with("api_key", &rest)).is_err(), "{table}");
    }
}
