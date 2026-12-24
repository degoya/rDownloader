//! The shortened form of a download address (RD-1650-28).
//!
//! Whoever may not operate the queue is told where a file comes from, not the address itself:
//! scheme, host, port and file name. One place builds that form for every way out -- REST
//! answers, the history's search, the event stream, MCP and notifications:
//!
//! * The login, the query and the fragment go.
//! * Of the path only the last segment stays, and only when it is shaped like a file name. A
//!   hoster's id or a token is none; the row's own file name stands in for it when it has one.
//! * A magnet link keeps its display name. Its trackers and web seeds go, and so does the info
//!   hash: with it the swarm is found, so it is the address.
//! * An address that does not parse keeps its scheme.
//!
//! An address in an error or a quoted answer may be written percent-encoded or with JSON's escaped
//! slashes; it is shortened in that spelling.
//!
//! A path on disk is no address and stays. An address with nothing but a host stays byte for
//! byte, and shortening twice changes nothing.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use url::Url;

const MAGNET: &str = "magnet:?";

/// How an address is written down.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Spelling {
    Plain,
    /// `https:\/\/`, as JSON may escape it.
    Json,
    /// `https%3A%2F%2F`, encoded this many times.
    Percent(u8),
}

/// What stands between the scheme and the rest, in each spelling.
const SEPARATORS: &[(&str, Spelling)] = &[
    ("://", Spelling::Plain),
    (r":\/\/", Spelling::Json),
    (r":\u002f\u002f", Spelling::Json),
    ("%3a%2f%2f", Spelling::Percent(1)),
    ("%253a%252f%252f", Spelling::Percent(2)),
];

/// How a magnet link begins, in each spelling it has.
const MAGNETS: &[(&str, Spelling)] = &[
    (MAGNET, Spelling::Plain),
    ("magnet%3a%3f", Spelling::Percent(1)),
    ("magnet%253a%253f", Spelling::Percent(2)),
];

/// What stays as it is in an encoded address.
const ENCODED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Longest ending a file name is recognised by, `torrent` among them.
const MAX_EXTENSION: usize = 8;

/// Longest ending of letters and digits together: `mp4`, `m2ts`, `par2`.
const MAX_MIXED_EXTENSION: usize = 4;

/// Endings of pages: `Movie.mkv.html` names a file, `4f7a91.html` a page about one.
const PAGE_EXTENSIONS: &[&str] = &["htm", "html", "php", "asp", "aspx", "jsp", "cgi"];

/// Whether `text` may hold an address at all: the quick question before the work.
#[must_use]
pub fn may_hold_address(text: &str) -> bool {
    text.contains("://") || next_address(text, 0).is_some()
}

/// `address` in its shortened form; `file_name` is what the row that carries it calls the file.
#[must_use]
pub fn shorten_address(address: &Url, file_name: Option<&str>) -> String {
    if address.scheme() == "magnet" {
        return shorten_magnet(address.as_str());
    }
    let mut short = address.clone();
    // Refused for an address that has no host and so no login either.
    let _ = short.set_password(None);
    let _ = short.set_username("");
    short.set_query(None);
    short.set_fragment(None);
    let last = address
        .path()
        .rsplit('/')
        .find(|segment| !segment.is_empty())
        .and_then(file_segment);
    if let Some(segment) = last {
        short.set_path(&format!("/{segment}"));
    } else {
        // An address that names no more than its host lost nothing a name could stand in for.
        let host_alone = matches!(address.path(), "" | "/") && address.query().is_none();
        short.set_path("");
        if !host_alone
            && let Some(name) = file_name.filter(|name| is_file_name(name))
            && let Ok(mut path) = short.path_segments_mut()
        {
            path.clear().push(name);
        }
    }
    short.into()
}

/// `text` with every address in it shortened, `None` when that changes nothing.
///
/// A text that is one address may take `file_name`; an address inside prose, a list or a line
/// of an export is shortened on its own.
#[must_use]
pub fn shorten_addresses(text: &str, file_name: Option<&str>) -> Option<String> {
    if !may_hold_address(text) {
        return None;
    }
    let whole = !text.contains(char::is_whitespace);
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    while let Some((start, spelling)) = next_address(text, done) {
        let end = if whole && start == 0 {
            text.len()
        } else {
            address_end(text, start)
        };
        out.push_str(&text[done..start]);
        let name = file_name.filter(|_| whole && start == 0);
        out.push_str(&shorten_spelled(&text[start..end], spelling, name));
        done = end;
    }
    out.push_str(&text[done..]);
    (out != text).then_some(out)
}

/// `token` shortened and written the way it was.
fn shorten_spelled(token: &str, spelling: Spelling, file_name: Option<&str>) -> String {
    let plain = match spelling {
        Spelling::Plain => return shorten_token(token, file_name),
        Spelling::Json => token
            .replace(r"\/", "/")
            .replace(r"\u002f", "/")
            .replace(r"\u002F", "/"),
        Spelling::Percent(times) => (0..times).fold(token.to_owned(), |text, _| {
            percent_decode_str(&text).decode_utf8_lossy().into_owned()
        }),
    };
    let short = shorten_token(&plain, file_name);
    if short == plain {
        return token.to_owned();
    }
    match spelling {
        Spelling::Plain => short,
        Spelling::Json => short.replace('/', r"\/"),
        Spelling::Percent(times) => (0..times).fold(short, |text, _| {
            utf8_percent_encode(&text, ENCODED).to_string()
        }),
    }
}

fn shorten_token(token: &str, file_name: Option<&str>) -> String {
    if starts_ignoring_case(token, MAGNET) {
        return shorten_magnet(token);
    }
    let Ok(address) = Url::parse(token) else {
        let scheme = token.find("://").map_or(0, |at| at + "://".len());
        return token[..scheme].to_owned();
    };
    let short = shorten_address(&address, file_name);
    // The parsed form is normalised; an address that lost nothing keeps its own spelling.
    if short == address.as_str() {
        token.to_owned()
    } else {
        short
    }
}

/// The display name as it was written, so a search for a part of it meets the stored text.
fn shorten_magnet(token: &str) -> String {
    let query = token.get(MAGNET.len()..).unwrap_or_default();
    let query = query.split('#').next().unwrap_or_default();
    query
        .split('&')
        .find(|pair| starts_ignoring_case(pair, "dn=") && pair.len() > "dn=".len())
        .map_or_else(|| "magnet:".to_owned(), |name| format!("{MAGNET}{name}"))
}

/// The part of a path's last segment that names a file, still percent-encoded. A path parameter
/// (`;jsessionid=...`) is none of it.
fn file_segment(segment: &str) -> Option<&str> {
    let name = segment.split(';').next().unwrap_or_default();
    let decoded = percent_decode_str(name).decode_utf8().ok()?;
    is_file_name(&decoded).then_some(name)
}

/// Whether `name` is shaped like a file name: a stem and a short ending, and nothing in it that
/// separates the parts of an address. A page's ending is looked behind.
pub(crate) fn is_file_name(name: &str) -> bool {
    if name.contains(['/', '\\', '?', '#']) || name.contains(char::is_control) {
        return false;
    }
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return false;
    };
    if PAGE_EXTENSIONS
        .iter()
        .any(|page| extension.eq_ignore_ascii_case(page))
    {
        return is_file_name(stem);
    }
    let digits = extension.bytes().filter(u8::is_ascii_digit).count();
    // `.001` numbers a volume and `.mp4` is a format; a longer run with digits in it is a time,
    // a counter or a piece of a signature.
    let lengths = if digits == 0 {
        1..=MAX_EXTENSION
    } else if digits == extension.len() {
        2..=3
    } else {
        2..=MAX_MIXED_EXTENSION
    };
    !stem.trim_matches('.').trim().is_empty()
        && lengths.contains(&extension.len())
        && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

/// Where the next address at or after `from` starts, and how it is written. One pass, because an
/// export holds thousands of them.
fn next_address(text: &str, from: usize) -> Option<(usize, Spelling)> {
    let bytes = &text.as_bytes()[from..];
    let written = |at: usize, forms: &[(&str, Spelling)]| {
        let rest = &bytes[at..];
        let stands = |form: &str| {
            rest.get(..form.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(form.as_bytes()))
        };
        forms
            .iter()
            .find(|(form, _)| stands(form))
            .map(|(_, spelling)| *spelling)
    };
    bytes.iter().enumerate().find_map(|(at, byte)| {
        let (start, spelling) = match byte {
            b'm' | b'M' => (at, written(at, MAGNETS)?),
            b':' | b'%' => {
                let spelling = written(at, SEPARATORS)?;
                (scheme_before(&bytes[..at])?, spelling)
            }
            _ => return None,
        };
        Some((from + start, spelling))
    })
}

/// Where the scheme that ends `text` starts: with a letter, so what stands before that one is
/// not part of it.
fn scheme_before(text: &[u8]) -> Option<usize> {
    let length = text
        .iter()
        .rev()
        .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
        .count();
    let scheme = text.len() - length;
    let letter = text[scheme..].iter().position(u8::is_ascii_alphabetic)?;
    Some(scheme + letter)
}

/// Where the address that starts at `start` ends in prose: at white space, a quote it stands in
/// or an angle bracket, without the punctuation of the sentence around it. Every other character
/// is taken in, because a rest left behind would be a part of the address.
fn address_end(text: &str, start: usize) -> usize {
    let quote = text[..start]
        .chars()
        .next_back()
        .filter(|before| matches!(before, '\'' | '`'));
    let token = &text[start..];
    let end = token
        .find(|character: char| {
            character.is_whitespace()
                || matches!(character, '"' | '<' | '>')
                || Some(character) == quote
        })
        .unwrap_or(token.len());
    let token = &token[..end];
    // The bracket of a placeholder is its own, not the sentence's.
    if token.ends_with(crate::REDACTION_PLACEHOLDER) {
        return start + end;
    }
    let bare = token.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '\\']);
    // A scheme alone (`https://`) has nothing behind its separator to give back.
    let shortest = token.find("://").map_or(0, |at| at + "://".len());
    start + bare.len().max(shortest)
}

fn starts_ignoring_case(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

#[cfg(test)]
#[path = "short_address_tests.rs"]
mod tests;
