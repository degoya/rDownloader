//! RD-1560-39: the grant lists a resolver leaves to `match_domains`.

use std::path::PathBuf;

use super::{LIST_WIDTH, render_list};
use crate::{PluginManifest, complete_manifest};

/// A resolver that writes its hosts once and leaves both grant lists to the packager.
const SOURCE: &str = r#"plugin_type = "resolver"
id = "019d0000-0000-7000-8000-00000000abcd"
name = "Fixture"
version = "1.0.0"
match_domains = [
  "one.example",
  "two.example", # a comment after an entry
]
max_concurrent_downloads = 1

[capabilities]
captcha = true

[capabilities.net_http]

[metadata]
description = "A fixture resolver."
"#;

fn manifest(text: &str) -> PluginManifest {
    toml::from_str(text).unwrap_or_else(|error| panic!("{error}\n{text}"))
}

fn grants() -> Vec<String> {
    [
        "one.example",
        "*.one.example",
        "two.example",
        "*.two.example",
    ]
    .map(str::to_owned)
    .to_vec()
}

#[test]
fn both_lists_are_written_where_the_manifest_leaves_them_out() {
    let completed = complete_manifest(SOURCE, None, None).expect("complete");
    let expected = SOURCE
        .replace(
            "]\nmax_concurrent_downloads",
            "]\ndownload_domains = [\n  \"one.example\", \"*.one.example\", \"two.example\", \
             \"*.two.example\"\n]\nmax_concurrent_downloads",
        )
        .replace(
            "[capabilities.net_http]\n",
            "[capabilities.net_http]\ndomains = [\n  \"one.example\", \"*.one.example\", \
             \"two.example\", \"*.two.example\"\n]\n",
        );
    assert_eq!(completed, expected);
    let parsed = manifest(&completed);
    assert_eq!(parsed.domains(), grants());
    assert_eq!(parsed.download_domains, grants());
    // Completed once, the manifest lists its domains: a second pass keeps every byte.
    assert_eq!(
        complete_manifest(&completed, None, None).expect("again"),
        completed
    );
}

#[test]
fn a_download_list_the_manifest_states_is_kept() {
    let own = SOURCE.replace(
        "max_concurrent_downloads = 1\n",
        "download_domains = [\"cdn.example\"]\nmax_concurrent_downloads = 1\n",
    );
    let parsed = manifest(&complete_manifest(&own, None, None).expect("complete"));
    assert_eq!(parsed.download_domains, ["cdn.example".to_owned()]);
    assert_eq!(parsed.domains(), grants());
}

#[test]
fn a_one_line_match_list_is_closed_on_its_own_line() {
    let one_line = SOURCE.replace(
        "match_domains = [\n  \"one.example\",\n  \"two.example\", # a comment after an entry\n]\n",
        "match_domains = [\"one.example\", \"two.example\"] # both\n",
    );
    let completed = complete_manifest(&one_line, None, None).expect("complete");
    assert!(
        completed.contains("# both\ndownload_domains = [\n"),
        "{completed}"
    );
    assert_eq!(manifest(&completed).download_domains, grants());
}

#[test]
fn a_manifest_that_lists_its_domains_is_left_alone() {
    let listed = SOURCE.replace(
        "[capabilities.net_http]\n",
        "[capabilities.net_http]\ndomains = [\"one.example\"]\n",
    );
    assert_eq!(
        complete_manifest(&listed, None, None).expect("complete"),
        listed
    );
    let without = SOURCE.replace("[capabilities.net_http]\n\n", "");
    assert_eq!(
        complete_manifest(&without, None, None).expect("complete"),
        without
    );
}

#[test]
fn what_derives_nothing_sensible_is_refused() {
    for (text, refusal) in [
        (
            SOURCE.replace(
                "match_domains = [\n  \"one.example\",\n  \"two.example\", # a comment after an \
                 entry\n]\n",
                "",
            ),
            "no match_domains",
        ),
        (
            SOURCE.replace("\"one.example\",\n", "\"*.one.example\",\n"),
            "no plain host name",
        ),
        (
            SOURCE.replace(
                "captcha = true\n\n[capabilities.net_http]\n",
                "captcha = true\nnet_http = {}\n",
            ),
            "a table of its own",
        ),
    ] {
        let error = complete_manifest(&text, None, None).expect_err(&text);
        assert!(format!("{error:#}").contains(refusal), "{text}: {error:#}");
    }
}

#[test]
fn a_list_fills_its_lines_up_to_the_width() {
    let entries: Vec<String> = (0..40)
        .map(|number| format!("host-{number:02}.example"))
        .collect();
    let text = render_list("domains", &entries);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.first(), Some(&"domains = ["));
    assert_eq!(lines.last(), Some(&"]"));
    let body = &lines[1..lines.len() - 1];
    for (index, line) in body.iter().enumerate() {
        assert!(line.starts_with("  \""), "{line}");
        assert!(line.len() <= LIST_WIDTH, "{line}");
        // Full: the next entry would not have fit.
        if let Some(next) = body.get(index + 1) {
            let first = next.trim_start().split(' ').next().unwrap_or_default();
            assert!(line.len() + 1 + first.len() > LIST_WIDTH, "{line}");
        }
    }
    assert!(
        body.last()
            .is_some_and(|line| line.ends_with("\"host-39.example\""))
    );
    let parsed: toml::Table = toml::from_str(&text).expect("TOML");
    assert_eq!(parsed["domains"].as_array().map(Vec::len), Some(40));
}

/// `xfs-generic` writes its hosts once: the package grants each of them and its subdomains,
/// in both lists, and nothing else.
#[test]
fn xfs_generic_grants_each_claimed_host_and_its_subdomains() {
    let root = std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR at run time");
    let path = PathBuf::from(root).join("../../plugins/xfs-generic/manifest.toml");
    let source = std::fs::read_to_string(&path).expect("the xfs-generic manifest");
    let table: toml::Table = toml::from_str(&source).expect("TOML");
    assert!(
        !table.contains_key("download_domains"),
        "left to the packager"
    );
    let hosts: Vec<String> = table["match_domains"]
        .as_array()
        .expect("match_domains")
        .iter()
        .filter_map(|host| host.as_str().map(str::to_owned))
        .collect();
    assert!(hosts.len() > 100, "only {} hosts", hosts.len());
    let expected: Vec<String> = hosts
        .iter()
        .flat_map(|host| [host.clone(), format!("*.{host}")])
        .collect();
    let completed = manifest(&complete_manifest(&source, None, None).expect("complete"));
    assert_eq!(completed.domains(), expected);
    assert_eq!(completed.download_domains, expected);
}
