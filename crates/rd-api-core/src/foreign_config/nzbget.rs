//! `nzbget.conf`: `Name=Value` lines, `#` comment lines, the servers as `Server1.Host=…`,
//! `Server2.…` and so on, numbers with gaps allowed (RD-1590-02). Passwords are plain text.
//!
//! The format as NZBGet's sample configuration documents it, read there and not copied.

use std::collections::BTreeMap;

use secrecy::SecretString;

use super::{ForeignServer, HINT_CIPHER_IGNORED, HINT_TLS_VERIFY_RELAXED, port_of, text_of};

const DEFAULT_PORT: u16 = 119;
const DEFAULT_CONNECTIONS: u32 = 4;

/// The options of one numbered block (`Server3.` → 3), borrowed from the text.
pub(super) type Numbered<'a> = BTreeMap<u32, Vec<(&'a str, &'a str)>>;

/// Whether `name` is an option of a numbered block such as `Server1.Host` or `Category2.Name`.
pub(super) fn is_numbered_option(name: &str) -> bool {
    ["Server", "Category"]
        .iter()
        .any(|prefix| split_numbered(name, prefix).is_some())
}

/// `Server12.Host` with prefix `Server` → `(12, "Host")`.
fn split_numbered<'a>(name: &'a str, prefix: &str) -> Option<(u32, &'a str)> {
    let rest = name.strip_prefix(prefix)?;
    let (number, field) = rest.split_once('.')?;
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((number.parse().ok()?, field))
}

/// Every numbered block with `prefix`, in number order; within one, the last value of a field wins.
pub(super) fn numbered<'a>(text: &'a str, prefix: &str) -> Numbered<'a> {
    let mut blocks = Numbered::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if let Some((number, field)) = split_numbered(name.trim(), prefix) {
            blocks
                .entry(number)
                .or_default()
                .push((field, value.trim()));
        }
    }
    blocks
}

/// The value of `field` in one block, matched without regard to case as NZBGet does.
pub(super) fn field<'a>(options: &[(&'a str, &'a str)], field: &str) -> Option<&'a str> {
    options
        .iter()
        .rev()
        .find(|(name, _)| name.eq_ignore_ascii_case(field))
        .map(|(_, value)| *value)
}

fn yes(value: &str) -> bool {
    value.eq_ignore_ascii_case("yes") || value.eq_ignore_ascii_case("true") || value == "1"
}

pub(super) fn servers(text: &str) -> Vec<ForeignServer> {
    numbered(text, "Server")
        .into_iter()
        .map(|(number, options)| server(number, &options))
        .collect()
}

fn server(number: u32, options: &[(&str, &str)]) -> ForeignServer {
    let get = |name: &str| field(options, name);
    let mut hints = Vec::new();
    let mut refusal = None;
    let tls = get("Encryption").is_some_and(yes);
    // `strict` is the default; `minimal` and `none` (older versions: `no`) relax it.
    if tls
        && get("CertVerification")
            .is_some_and(|value| !value.is_empty() && !value.eq_ignore_ascii_case("strict"))
    {
        hints.push(HINT_TLS_VERIFY_RELAXED);
    }
    if get("Cipher").is_some_and(|value| !value.is_empty()) {
        hints.push(HINT_CIPHER_IGNORED);
    }
    let port = port_of(get("Port"), DEFAULT_PORT).unwrap_or_else(|code| {
        refusal = Some(code);
        0
    });
    let host = get("Host").unwrap_or_default().to_owned();
    let name = text_of(get("Name"))
        .or_else(|| text_of(Some(host.as_str())))
        .unwrap_or_else(|| format!("Server{number}"));
    ForeignServer {
        key: format!("Server{number}"),
        name,
        host,
        port,
        tls,
        username: text_of(get("Username")),
        password: get("Password")
            .filter(|value| !value.is_empty())
            .map(|value| SecretString::from(value.to_owned())),
        connections: get("Connections")
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(DEFAULT_CONNECTIONS),
        rank: get("Level")
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0),
        enabled: get("Active").is_none_or(yes),
        quota_bytes: None,
        hints,
        ignored: ignored(&get),
        refusal,
    }
}

/// The settings without a counterpart here that differ from NZBGet's default.
fn ignored<'v>(get: &impl Fn(&str) -> Option<&'v str>) -> Vec<&'static str> {
    const FIELDS: &[(&str, &[&str])] = &[
        ("Retention", &["", "0"]),
        ("Optional", &["", "no"]),
        ("Group", &["", "0"]),
        ("JoinGroup", &["", "no"]),
        ("IpVersion", &["", "auto"]),
        ("Notes", &[""]),
    ];
    FIELDS
        .iter()
        .filter(|(field, defaults)| {
            get(field).is_some_and(|value| {
                !defaults
                    .iter()
                    .any(|default| default.eq_ignore_ascii_case(value))
            })
        })
        .map(|(field, _)| *field)
        .collect()
}
