//! IPv6 addresses in the texts [`crate::text_scrub`] scrubs, beside its IPv4 rule: a public one
//! points at a single household. Both become `[host]`, a port with them.
//!
//! No pattern decides, `Ipv6Addr` does, on a run of letters, digits, `_`, `:` and `.` between two
//! borders: `rd_scheduler::resolve_log` never yields a part that looks like an address, and a
//! time (`16:22:01`) or a six-part MAC address does not parse. Three things parse and need a word:
//!
//! * **`dead::beef`, `a::b`**: hexadecimal letters around a `::` and no digit are taken for a
//!   path in the program and kept. No address on the internet looks like that, all of them begin
//!   with 2 or 3. In brackets or with a zone it is an address all the same. With a digit
//!   (`e2e::cafe`) it goes: a lost word costs less than a published address.
//! * **eight parts of two digits each** are a long MAC address or a piece of a fingerprint and
//!   stay, for the same reason: an address on the internet begins with a part of four.
//! * **`::` alone** is the unspecified address and goes like `0.0.0.0`, as `::1` goes like
//!   `127.0.0.1`; attached to `>`, `{` and the like (`<T>::{`) it is Rust and stays.

use std::net::Ipv6Addr;

const PLACEHOLDER: &str = "[host]";

/// An address at the start of a text: its own length, and that with a port written after it
/// without brackets.
struct Leading {
    address: usize,
    with_port: usize,
}

/// `word` with every IPv6 address replaced, and how many there were.
pub(crate) fn replace_ipv6(word: &str) -> (String, u64) {
    let mut out = String::with_capacity(word.len());
    let mut copied = 0;
    let mut at = 0;
    let mut found = 0;
    while let Some(start) = word[at..].find(is_run).map(|offset| at + offset) {
        let end = word[start..]
            .find(|character: char| !is_run(character))
            .map_or(word.len(), |offset| start + offset);
        at = end;
        if let Some((from, to)) = address_in(word, start, end) {
            out.push_str(&word[copied..from]);
            out.push_str(PLACEHOLDER);
            copied = to;
            at = at.max(to);
            found += 1;
        }
    }
    out.push_str(&word[copied..]);
    (out, found)
}

fn is_run(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '_' | ':' | '.')
}

/// Where in `word` the address of the run `start..end` begins and ends, with its brackets, zone
/// and port. A label before it (`peer:2001:db8::1`) is stepped over, a path (`module::`) is not.
fn address_in(word: &str, start: usize, end: usize) -> Option<(usize, usize)> {
    let mut from = start;
    loop {
        let rest = &word[from..end];
        if let Some(leading) = leading_address(rest) {
            let address_end = from + leading.address;
            let zone = if address_end == end {
                zone_length(&word[end..])
            } else {
                0
            };
            let to = if zone > 0 {
                address_end + zone
            } else {
                from + leading.with_port
            };
            if word[..from].ends_with('[') && word[to..].starts_with(']') {
                let closed = to + 1;
                return Some((from - 1, closed + port_length(&word[closed..])));
            }
            if zone > 0 || !is_something_else(&rest[..leading.address], &word[..from], &word[to..])
            {
                return Some((from, to));
            }
        }
        let colon = rest.find(':')?;
        let path = rest[colon..].starts_with("::") && !rest[colon..].starts_with(":::");
        if colon == 0 || path {
            return None;
        }
        from += colon + 1;
    }
}

/// The longest address `text` begins with; what follows it can only be the end of a sentence, a
/// colon or a port.
fn leading_address(text: &str) -> Option<Leading> {
    let mut candidate = text;
    loop {
        if is_address(candidate) {
            return Some(Leading {
                address: candidate.len(),
                with_port: candidate.len(),
            });
        }
        if let Some((address, port)) = candidate.rsplit_once(':')
            && port.len() <= 5
            && port.bytes().all(|byte| byte.is_ascii_digit())
            && is_address(address)
        {
            let with_port = if port.is_empty() {
                address.len()
            } else {
                candidate.len()
            };
            return Some(Leading {
                address: address.len(),
                with_port,
            });
        }
        candidate = candidate.rsplit_once('.')?.0;
    }
}

fn is_address(text: &str) -> bool {
    text.parse::<Ipv6Addr>().is_ok()
}

/// What parses as an address and is none; the reasons are in the module documentation.
fn is_something_else(address: &str, before: &str, after: &str) -> bool {
    if address == "::" {
        return before.ends_with(['>', ')', ']']) || after.starts_with(['{', '<', '(', '[', '*']);
    }
    if address.contains("::") {
        return !address.bytes().any(|byte| byte.is_ascii_digit());
    }
    address.split(':').all(|part| part.len() == 2)
}

/// The length of a zone, `%eth0`, at the start of `text`, or 0.
fn zone_length(text: &str) -> usize {
    let Some(zone) = text.strip_prefix('%') else {
        return 0;
    };
    let length = zone
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')))
        .unwrap_or(zone.len());
    match zone[..length].trim_end_matches(['-', '.']).len() {
        0 => 0,
        length => length + 1,
    }
}

/// The length of a port, `:443`, at the start of `text`, or 0.
fn port_length(text: &str) -> usize {
    let Some(port) = text.strip_prefix(':') else {
        return 0;
    };
    let digits = port.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=5).contains(&digits) {
        digits + 1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use crate::text_scrub::{HOST, Tally, URL, scrub_text};

    fn scrub(text: &str) -> (String, Tally) {
        let mut tally = Tally::new();
        let scrubbed = scrub_text(text, &[], &mut tally);
        (scrubbed, tally)
    }

    #[test]
    fn an_address_is_replaced_in_every_form_and_place() {
        for (text, expected) in [
            ("2001:db8:0:0:8:800:200c:417a", "[host]"),
            ("2001:0DB8:0000:0000:0008:0800:200C:417A", "[host]"),
            ("from 2001:db8::7 port 563", "from [host] port 563"),
            ("[2001:db8::7]", "[host]"),
            (
                "refused by [2001:db8::7]:443, again",
                "refused by [host], again",
            ),
            ("fe80::1%eth0", "[host]"),
            ("via [fe80::a:b%wlp3s0]:8080.", "via [host]."),
            ("on fe80::1%eth0.", "on [host]."),
            ("::ffff:192.0.2.123", "[host]"),
            ("peer ::ffff:192.0.2.1.", "peer [host]."),
            ("lost 2001:db8::7.", "lost [host]."),
            ("(2001:db8::7), then", "([host]), then"),
            ("2001:db8::7: connection reset", "[host]: connection reset"),
            ("\"2001:db8::7\"", "\"[host]\""),
            ("addr=2001:db8::7;", "addr=[host];"),
            ("node:2001:db8::7", "node:[host]"),
            ("2001:db8::/32", "[host]/32"),
            ("2001:db8::7->2001:db8::8", "[host]->[host]"),
            ("2001:db8:0:0:0:0:0:7:443", "[host]"),
            // Digits or not, brackets and a zone say what it is.
            ("[dead::beef]:80", "[host]"),
            ("fd::a%lan", "[host]"),
            // Loopback and unspecified, as the IPv4 rule has them.
            ("127.0.0.1 and 0.0.0.0:9666", "[host] and [host]"),
            ("::1 and [::1]:9666", "[host] and [host]"),
            ("listening on [::]:9666", "listening on [host]"),
            ("listening on ::", "listening on [host]"),
        ] {
            let (scrubbed, tally) = scrub(text);
            assert_eq!(scrubbed, expected, "{text}");
            assert_eq!(
                tally.get(HOST).copied(),
                Some(expected.matches("[host]").count() as u64),
                "{text}"
            );
        }
    }

    #[test]
    fn an_address_in_a_url_goes_with_the_url() {
        let (scrubbed, tally) = scrub("GET https://[2001:db8::7]:8443/f?x=1 failed");
        assert_eq!(scrubbed, "GET https://[url] failed");
        assert_eq!(tally.get(URL), Some(&1));
    }

    #[test]
    fn what_only_looks_like_an_address_stays() {
        for text in [
            "at 16:22:01, done",
            "2026-12-28T10:00:00.000Z",
            "rd_scheduler::resolve_log failed",
            "std::net::Ipv6Addr",
            "Error::Timeout, a::b and a::b::c",
            "dead::beef",
            "<T>::{a, b}",
            "sha256:9f86d081884c7d659a2feaa0c55ad015",
            "00:1a:2b:3c:4d:5e",
            "00:1a:2b:ff:fe:3c:4d:5e",
            "9f:86:d0:81:88:4c:7d:65:9a:2f:ea:a0:c5:5a:d0:15",
            "ratio 3:2, step 4: done",
        ] {
            let (scrubbed, tally) = scrub(text);
            assert_eq!(scrubbed, text);
            assert!(tally.is_empty(), "{text}: {tally:?}");
        }
    }
}
