//! `sabnzbd.ini`: the servers under `[servers]`, one `[[name]]` each (RD-1590-02).
//!
//! The format as SABnzbd's `config.py` writes it, read there and not copied. A password is plain
//! text unless it holds a `#`, a space, a control character or anything outside ASCII 33–126;
//! then it is `!!!encoded!!!` followed by `"%2x"` of each character — two hex digits, a character
//! below 16 padded with a SPACE instead of a zero (`" 9"` for a tab). A character above U+00FF
//! has more than two digits and does not read back; such a password is refused with a reason
//! wherever the digits no longer pair up.

use secrecy::{SecretString, zeroize::Zeroizing};

use super::{
    ForeignServer, HINT_CIPHER_IGNORED, HINT_QUOTA_UNREADABLE, HINT_QUOTA_WITHOUT_RESET,
    HINT_TLS_VERIFY_RELAXED, REFUSAL_PASSWORD_UNDECODABLE, configobj, port_of, text_of,
};

const ENCODED_PREFIX: &str = "!!!encoded!!!";

/// SABnzbd's defaults for a field the file leaves out.
const DEFAULT_PORT: u16 = 119;
const DEFAULT_CONNECTIONS: u32 = 8;
/// `ssl_verify` 3 is "strict", SABnzbd's default.
const STRICT_VERIFY: i64 = 3;

pub(super) fn servers(text: &str) -> Vec<ForeignServer> {
    let document = configobj::parse(text);
    let Some(section) = document.section("servers") else {
        return Vec::new();
    };
    section.children.iter().map(server).collect()
}

fn server(section: &configobj::Section<'_>) -> ForeignServer {
    let get = |key: &str| section.get(key).map(str::trim);
    let flag = |key: &str, default: bool| {
        get(key)
            .filter(|value| !value.is_empty())
            .map_or(default, |value| value != "0")
    };
    let number = |key: &str| get(key).and_then(|value| value.parse::<i64>().ok());
    let mut hints = Vec::new();
    let mut refusal = None;
    let tls = flag("ssl", false);
    if tls && number("ssl_verify").is_some_and(|level| level < STRICT_VERIFY) {
        hints.push(HINT_TLS_VERIFY_RELAXED);
    }
    if get("ssl_ciphers").is_some_and(|value| !value.is_empty()) {
        hints.push(HINT_CIPHER_IGNORED);
    }
    let quota_bytes = match get("quota").filter(|value| !value.is_empty()) {
        None => None,
        Some(value) => match quota(value) {
            Some(0) => None,
            Some(bytes) => {
                hints.push(HINT_QUOTA_WITHOUT_RESET);
                Some(bytes)
            }
            None => {
                hints.push(HINT_QUOTA_UNREADABLE);
                None
            }
        },
    };
    let port = port_of(get("port"), DEFAULT_PORT).unwrap_or_else(|code| {
        refusal = Some(code);
        0
    });
    let password = match get("password").map(decode_password) {
        None | Some(Ok(None)) => None,
        Some(Ok(Some(password))) => Some(password),
        Some(Err(Undecodable)) => {
            refusal = refusal.or(Some(REFUSAL_PASSWORD_UNDECODABLE));
            None
        }
    };
    let name = text_of(get("displayname")).unwrap_or_else(|| section.name.to_owned());
    ForeignServer {
        key: section.name.to_owned(),
        name,
        host: get("host").unwrap_or_default().to_owned(),
        port,
        tls,
        username: text_of(get("username")),
        password,
        connections: number("connections").map_or(DEFAULT_CONNECTIONS, |count| {
            u32::try_from(count.max(0)).unwrap_or(u32::MAX)
        }),
        rank: number("priority").unwrap_or(0),
        enabled: flag("enable", true),
        quota_bytes,
        hints,
        ignored: ignored(&get),
        refusal,
    }
}

/// The settings without a counterpart here that the file sets to something else than SABnzbd's
/// default, so the preview names only what the person changed.
fn ignored<'v>(get: &impl Fn(&str) -> Option<&'v str>) -> Vec<&'static str> {
    const FIELDS: &[(&str, &[&str])] = &[
        ("retention", &["", "0"]),
        ("optional", &["", "0"]),
        ("required", &["", "0"]),
        ("timeout", &["", "60"]),
        ("pipelining_requests", &["", "1"]),
        ("expire_date", &[""]),
        ("notes", &[""]),
    ];
    FIELDS
        .iter()
        .filter(|(field, defaults)| get(field).is_some_and(|value| !defaults.contains(&value)))
        .map(|(field, _)| *field)
        .collect()
}

/// A quota as SABnzbd writes it: a number with an optional `K`, `M`, `G`, `T` or `P` (powers of
/// 1024), e.g. `500G`.
pub(super) fn quota(value: &str) -> Option<u64> {
    let value = value.trim();
    let (number, unit) = match value.char_indices().last() {
        Some((index, last)) if last.is_ascii_alphabetic() => (&value[..index], Some(last)),
        _ => (value, None),
    };
    let exponent = match unit.map(|unit| unit.to_ascii_uppercase()) {
        None | Some('B') => 0,
        Some('K') => 1,
        Some('M') => 2,
        Some('G') => 3,
        Some('T') => 4,
        Some('P') => 5,
        Some(_) => return None,
    };
    let number: f64 = number.trim().parse().ok()?;
    if !number.is_finite() || number < 0.0 {
        return None;
    }
    let bytes = number * 1024_f64.powi(exponent);
    // Saturates at `u64::MAX` by definition of the cast; a quota that large is no quota.
    Some(bytes.round() as u64)
}

/// The password as SABnzbd meant it: `Ok(None)` when empty, `Err` when it does not decode.
pub(super) fn decode_password(value: &str) -> Result<Option<SecretString>, Undecodable> {
    let Some(encoded) = value.strip_prefix(ENCODED_PREFIX) else {
        return Ok((!value.is_empty()).then(|| SecretString::from(value.to_owned())));
    };
    let digits = encoded.as_bytes();
    if digits.len() % 2 != 0 {
        return Err(Undecodable);
    }
    // Zeroed when a later pair refuses what was decoded so far.
    let mut decoded = Zeroizing::new(String::with_capacity(digits.len() / 2));
    for pair in digits.as_chunks::<2>().0 {
        // `"%2x"` pads with a space in front, never behind and never two.
        let high = match pair[0] {
            b' ' => 0,
            digit => hex(digit).ok_or(Undecodable)?,
        };
        let low = hex(pair[1]).ok_or(Undecodable)?;
        decoded.push(char::from(high * 16 + low));
    }
    if decoded.is_empty() {
        return Ok(None);
    }
    Ok(Some(SecretString::from(std::mem::take(&mut *decoded))))
}

/// A password whose hex digits do not pair up.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct Undecodable;

fn hex(digit: u8) -> Option<u8> {
    char::from(digit)
        .to_digit(16)
        .and_then(|value| u8::try_from(value).ok())
}
