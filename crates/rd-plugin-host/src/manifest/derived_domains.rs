//! The two grant lists a resolver may leave to `rd-pack plugin package`: `download_domains` and
//! `[capabilities.net_http] domains`, derived from `match_domains` (RD-1560-39).
//!
//! A resolver that serves several sites and fetches from each site and its subdomains repeated
//! its host list three times: what it claims, what a transfer may reach, and the sandbox
//! boundary. `xfs-generic` carried 206 hosts and twice 412 grants, kept in step by hand. Such a
//! manifest now writes the hosts once, in `match_domains`, and opts in by leaving `domains` out
//! of its `[capabilities.net_http]` table; packaging writes the two lists into the copy it
//! signs, so the package is as complete as before and nothing downstream reads a shorter list.
//!
//! The rule, textual like the rest of the completion and mirrored by `completed_manifest` in
//! `scripts/lib/plugin-drift.sh`:
//!
//! - it applies only to a manifest whose `[capabilities.net_http]` table names no `domains`; such a
//!   table is refused without `match_domains`, and a manifest that lists its domains keeps them;
//! - every `match_domains` host stands for itself and its subdomains: `host`, `*.host`, in the
//!   order of `match_domains`; a wildcard there is refused, since it derives nothing sensible;
//! - `domains = [...]` goes directly below the `[capabilities.net_http]` line;
//!   `download_domains = [...]`, when the manifest leaves it out, directly below the line that
//!   closes `match_domains`;
//! - each list is written as [`render_list`] lays it out: two spaces in, as many quoted entries
//!   a line as fit into [`LIST_WIDTH`] columns, the closing `]` on a line of its own.

use anyhow::{Result, bail};

use super::complete::{line_key, table_header};

/// The widest line a written list has, its trailing comma included; rustfmt's width.
pub(crate) const LIST_WIDTH: usize = 100;

/// The header of the table whose missing `domains` asks for the derivation.
const NET_HTTP: &str = "capabilities.net_http";

/// `source` with the two grant lists written in, or `None` when the manifest does not ask for
/// them; see the module documentation.
pub(crate) fn derive_domains(source: &str, parsed: &toml::Table) -> Result<Option<String>> {
    let net_http = parsed
        .get("capabilities")
        .and_then(toml::Value::as_table)
        .and_then(|capabilities| capabilities.get("net_http"))
        .and_then(toml::Value::as_table);
    let Some(net_http) = net_http else {
        return Ok(None);
    };
    if net_http.contains_key("domains") {
        return Ok(None);
    }
    let hosts = match_domains(parsed)?;
    let grants: Vec<String> = hosts
        .iter()
        .flat_map(|host| [host.clone(), format!("*.{host}")])
        .collect();
    let mut download = (!parsed.contains_key("download_domains"))
        .then(|| render_list("download_domains", &grants));
    let mut domains = Some(render_list("domains", &grants));

    let mut derived = String::with_capacity(source.len() * 3);
    let mut top_level = true;
    let mut in_match = false;
    for line in source.split_inclusive('\n') {
        let trimmed = line.trim();
        let header = table_header(trimmed);
        top_level &= header.is_none();
        if top_level && line_key(trimmed) == Some("match_domains") {
            in_match = true;
        }
        let closes_match = in_match && value_part(trimmed).ends_with(']');
        derived.push_str(line);
        let block = if closes_match {
            in_match = false;
            download.take()
        } else if header == Some(NET_HTTP) {
            domains.take()
        } else {
            None
        };
        if let Some(block) = block {
            if !line.ends_with('\n') {
                derived.push('\n');
            }
            derived.push_str(&block);
        }
    }
    if domains.is_some() {
        bail!("write [capabilities.net_http] as a table of its own to have its domains derived");
    }
    if download.is_some() || in_match {
        bail!("write match_domains as a top-level array to have the grants derived from it");
    }
    Ok(Some(derived))
}

/// The hosts the grants derive from: every entry a plain host name.
fn match_domains(parsed: &toml::Table) -> Result<Vec<String>> {
    let Some(entries) = parsed.get("match_domains").and_then(toml::Value::as_array) else {
        bail!(
            "[capabilities.net_http] names no domains and there is no match_domains to derive \
             them from"
        );
    };
    if entries.is_empty() {
        bail!("match_domains is empty: there is nothing to derive the net_http domains from");
    }
    entries
        .iter()
        .map(|entry| match entry.as_str() {
            Some(host) if !host.is_empty() && !host.contains('*') => Ok(host.to_owned()),
            _ => bail!(
                "match_domains entry {entry} is no plain host name; with a wildcard, list the \
                 domains under [capabilities.net_http] yourself"
            ),
        })
        .collect()
}

/// A line without its trailing comment. Host names hold no `#`, so a plain cut serves.
fn value_part(line: &str) -> &str {
    line.split_once('#')
        .map_or(line, |(value, _)| value)
        .trim_end()
}

/// `key = [` and the entries, as many to a line as fit into [`LIST_WIDTH`], then `]`.
pub(crate) fn render_list(key: &str, entries: &[String]) -> String {
    let mut text = format!("{key} = [\n");
    let mut line = String::new();
    for (index, entry) in entries.iter().enumerate() {
        let comma = if index + 1 < entries.len() { "," } else { "" };
        let item = format!("\"{entry}\"{comma}");
        if !line.is_empty() && line.len() + 1 + item.len() > LIST_WIDTH {
            text.push_str(&line);
            text.push('\n');
            line.clear();
        }
        if line.is_empty() {
            line.push_str("  ");
        } else {
            line.push(' ');
        }
        line.push_str(&item);
    }
    if !line.is_empty() {
        text.push_str(&line);
        text.push('\n');
    }
    text.push_str("]\n");
    text
}

#[cfg(test)]
#[path = "derived_domains_tests.rs"]
mod tests;
