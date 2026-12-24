//! Tests for [`super`]: per kind of claim, more is named and the same set or less is not
//! (RD-1650-29).

use super::*;
use crate::tests::{TEST_PUBLIC_KEY, fixture_manifest};

fn list(entries: &[&str]) -> Vec<String> {
    entries.iter().map(|entry| (*entry).to_owned()).collect()
}

fn claims(manifest: &str) -> Claims {
    Claims::of(&toml::from_str(manifest).expect("manifest"))
}

/// The fixture resolver with `edit` applied.
fn resolver(edit: impl FnOnce(String) -> String) -> Claims {
    claims(&edit(fixture_manifest(TEST_PUBLIC_KEY)))
}

/// A manifest of an `[extension]` type with `extension` below its slug and `top` above it.
fn extension(plugin_type: &str, top: &str, extension: &str) -> Claims {
    claims(&format!(
        r#"plugin_type = "{plugin_type}"
id = "019d0000-0000-7000-8000-00000000abcd"
name = "Fixture"
version = "1.2.3"
{top}

[metadata]
description = "A fixture"

[extension]
slug = "fixture"
{extension}
"#
    ))
}

#[test]
fn links_are_patterns_aliases_schemes_containers_and_sites() {
    assert_eq!(
        resolver(|manifest| manifest).links,
        ["example.test"],
        "a resolver without a list takes the links of its addresses"
    );
    let hoster = resolver(|manifest| {
        manifest.replace(
            "max_concurrent_downloads = 1\n",
            "max_concurrent_downloads = 1\nmatch_domains = [\"files.example.test\"]\n",
        ) + "host_aliases = [[\"short.test\", \"files.example.test\"]]\n"
    });
    assert_eq!(hoster.links, ["files.example.test", "short.test"]);
    assert_eq!(
        extension("remote-job", "", "containers = [\"torrent\", \"nzb\"]").links,
        [".torrent", ".nzb"]
    );
    assert_eq!(extension("enricher", "", "claims = []").links, ["*"]);
    // One site, spelled either way.
    let site = extension("enricher", "", "claims = [\"video.test\"]");
    assert_eq!(site.links, ["video.test", "*.video.test"]);
    let same = extension("enricher", "", "claims = [\"*.Video.test\"]");
    assert!(same.beyond(&site).is_empty() && site.beyond(&same).is_empty());
    let every = extension("enricher", "", "claims = []");
    assert_eq!(every.beyond(&site).links, ["*"]);
    assert!(site.beyond(&every).is_empty());
}

/// A generic crawler is asked for any address nobody else took, so becoming one is new.
#[test]
fn a_crawler_that_becomes_generic_takes_more_links() {
    let named = extension("crawler", "", "claims = []");
    let generic = extension("crawler", "", "claims = []\ngeneric = true");
    assert_eq!(generic.beyond(&named).links, ["generic"]);
}

#[test]
fn a_generic_crawler_that_names_its_service_takes_no_more_links() {
    let named = extension("crawler", "", "claims = []");
    let generic = extension("crawler", "", "claims = []\ngeneric = true");
    assert!(named.beyond(&generic).is_empty());
}

/// A wider wildcard is new, a narrower one or a host below it is not; `*` is every host but no
/// protocol and no container.
#[test]
fn a_wildcard_covers_what_lies_below_it() {
    let held = Claims {
        links: list(&["*.example.test", "ftp://"]),
        ..Claims::default()
    };
    let wanted = |links: &[&str]| {
        Claims {
            links: list(links),
            ..Claims::default()
        }
        .beyond(&held)
        .links
    };
    assert!(wanted(&["cdn.example.test", "*.eu.example.test", "ftp://"]).is_empty());
    assert_eq!(
        wanted(&["example.test", "*.test", "*", "ftps://", ".nzb", "*"]),
        ["example.test", "*.test", "*", "ftps://", ".nzb"]
    );
    let every = Claims {
        links: list(&["*"]),
        ..Claims::default()
    };
    let more = Claims {
        links: list(&["any.test", "*.any.test", "sftp://", ".dlc"]),
        ..Claims::default()
    };
    assert_eq!(more.beyond(&every).links, ["sftp://", ".dlc"]);
}

#[test]
fn network_targets_count_by_what_they_reach() {
    let held = Permissions {
        granted: list(&["net_http", "net_stream:21,990"]),
        http_domains: list(&["*.example.test"]),
        stream_hosts: list(&["ftp.example.test"]),
    };
    let same = Permissions {
        granted: list(&["net_stream:990,21", "net_http"]),
        http_domains: list(&["api.example.test", "*.example.test"]),
        stream_hosts: list(&["ftp.example.test", "ftp.example.test"]),
    };
    assert!(!same.widens(&held));
    let fewer_ports = Permissions {
        granted: list(&["net_stream:990"]),
        ..Permissions::default()
    };
    assert!(!fewer_ports.widens(&held));
    let more = Permissions {
        granted: list(&["net_stream:21,22"]),
        http_domains: list(&["*.test"]),
        stream_hosts: list(&["*.example.test"]),
    };
    let added = more.beyond(&held);
    assert_eq!(added.granted, ["net_stream:22"], "only the new port");
    assert_eq!(added.http_domains, ["*.test"]);
    assert_eq!(added.stream_hosts, ["*.example.test"]);
}

/// A host the plugin talks to anyway is no new download address.
#[test]
fn a_download_address_is_new_only_beyond_the_web_addresses() {
    let with = |hosts: &str| {
        resolver(|manifest| {
            manifest.replace(
                "max_concurrent_downloads = 1\n",
                &format!("max_concurrent_downloads = 1\ndownload_domains = [{hosts}]\n"),
            )
        })
    };
    let held = with(r#""example.test""#);
    assert!(held.download_domains.is_empty());
    let more = with(r#""example.test", "cdn.test""#);
    assert_eq!(more.beyond(&held).download_domains, ["cdn.test"]);
    assert!(held.beyond(&more).is_empty());
}

#[test]
fn credentials_are_accounts_and_where_they_are_sent() {
    let with = |hosts: &str| {
        resolver(|manifest| {
            manifest
                + &format!(
                    "secret_reference = \"fixture_key\"\nsecret_domains = [{hosts}]\ncookie_scope = \"https://example.test/\"\n"
                )
        })
    };
    let held = with(r#""*.api.test""#);
    assert_eq!(
        held.credentials,
        [
            "account:fixture",
            "secret:fixture_key:*.api.test",
            "cookies:example.test"
        ]
    );
    assert!(with(r#""v2.api.test""#).beyond(&held).is_empty());
    assert_eq!(
        with(r#""*.api.test", "api.test""#)
            .beyond(&held)
            .credentials,
        ["secret:fixture_key:api.test"]
    );
    let crawler = extension("crawler", "", "claims = [\"Box\"]");
    assert_eq!(crawler.credentials, ["account:box"]);
    let more = extension("crawler", "", "claims = [\"box\", \"mega\"]");
    assert_eq!(more.beyond(&crawler).credentials, ["account:mega"]);
    let keys = extension(
        "stream-transform",
        "secret_fragment_domains = [\"mega.test\"]",
        "claims = []",
    );
    assert_eq!(keys.credentials, ["link_key:mega.test"]);
}

/// The package's files come with the type, so a plugin that becomes an upload claims them.
#[test]
fn a_type_brings_what_its_world_allows() {
    let step = extension("postprocess", "", "");
    assert_eq!(
        step.kind_access,
        ["package_files_read", "package_files_rename"]
    );
    let upload = extension("storage", "", "");
    assert_eq!(upload.beyond(&step).kind_access, ["package_files_upload"]);
    assert!(step.beyond(&upload).is_empty());
    assert!(extension("notifier", "", "").is_empty());
}
