//! Value-level scrubbing of the free texts a log record takes along when it leaves this machine:
//! in the bundle's `recent-errors.json` (RD-1590-15), an exported log and a copied entry.
//!
//! The capture layer already removes secrets (`rd_core::redact_text`). What it leaves is what
//! the log viewer on the person's own machine needs and a bundle sent to somebody else must not
//! carry: which files were downloaded, from which server and through which subscription. A
//! message, an `error`, a `reason` or a tool's `output` quotes those freely, so every text that
//! goes into the bundle passes through [`scrub_text`] first, which replaces, in this order:
//!
//! 1. values the record set carried in a field outside the allowlist (`fields.file`,
//!    `fields.host`, `fields.subscription`, ...) wherever they recur in a text, by `[<field>]`;
//! 2. Usenet message ids in angle brackets by `<[message-id]>`;
//! 3. what follows yt-dlp's `Destination:` and precedes "has already been downloaded", and a
//!    quoted segment that ends in a file extension, by `[file]`;
//! 4. the media id after an extractor tag (`[youtube] <id>:`) by `[media-id]`;
//! 5. word by word: a URL down to its scheme (`https://[url]`), a file system path, any
//!    `local@domain` (a message id without brackets, an address), a file name with a known
//!    extension, a host name or an IP address (IPv6: [`crate::ipv6_scrub`]).
//!
//! It works by pattern. A name that looks like ordinary words -- a title without an extension,
//! quoted nowhere and carried in no removed field -- can remain; the preview says so beside the
//! counts (`diagnostics.bundle.redaction.log_free_text`).

use std::collections::BTreeMap;

/// What a text lost, by kind; the keys are the `kind` constants below.
pub(crate) type Tally = BTreeMap<&'static str, u64>;

/// A recurring value of a removed field.
pub(crate) const ECHO: &str = "echo";
/// A Usenet message id, bracketed or not.
pub(crate) const MESSAGE_ID: &str = "message_id";
/// A URL, cut down to its scheme.
pub(crate) const URL: &str = "url";
/// A file system path.
pub(crate) const PATH: &str = "path";
/// A file name.
pub(crate) const FILE: &str = "file";
/// A host name or an IP address.
pub(crate) const HOST: &str = "host";
/// A media site's id of what was fetched.
pub(crate) const MEDIA_ID: &str = "media_id";

/// Every kind, in the order the preview lists them.
pub(crate) const KINDS: &[&str] = &[ECHO, MESSAGE_ID, URL, PATH, FILE, HOST, MEDIA_ID];

/// Extensions that make a word a file name. Lower case; `rNN` and `NNN` volumes are matched
/// apart.
const FILE_EXTENSIONS: &[&str] = &[
    "3gp", "7z", "aac", "ass", "avi", "azw3", "bin", "cbr", "cbz", "conf", "db", "deb", "dmg",
    "epub", "exe", "flac", "flv", "gif", "gz", "heic", "img", "ini", "iso", "jpeg", "jpg", "js",
    "json", "log", "m2ts", "m3u", "m3u8", "m4a", "m4b", "m4v", "mka", "mkv", "mobi", "mov", "mp3",
    "mp4", "mpeg", "mpg", "msi", "nfo", "nzb", "ogg", "opus", "par2", "part", "pdf", "png", "py",
    "rar", "rpm", "rs", "sfv", "sh", "sqlite3", "srt", "sub", "tar", "temp", "tmp", "toml",
    "torrent", "ts", "txt", "vtt", "wav", "webm", "webp", "wmv", "xz", "yaml", "yml", "ytdl",
    "zip", "zst",
];

/// Generic top-level domains a host name in a log line ends in. Every two-letter label counts
/// as a country domain besides these; a longer one outside the list is taken for a dotted code
/// (`http.status`) and left alone.
const GENERIC_TOP_LEVEL: &[&str] = &[
    "app", "biz", "cloud", "club", "com", "dev", "edu", "gov", "host", "info", "io", "lan", "live",
    "local", "media", "name", "net", "network", "news", "online", "org", "pro", "server", "site",
    "space", "stream", "tech", "top", "website", "xyz",
];

/// Characters a word may be wrapped in that are not part of what it names.
fn is_edge(character: char) -> bool {
    matches!(
        character,
        '"' | '\''
            | '('
            | ')'
            | '['
            | ']'
            | '{'
            | '}'
            | '<'
            | '>'
            | ','
            | ';'
            | '!'
            | '?'
            | '.'
            | ':'
            | '\\'
            | '`'
    )
}

fn bump(tally: &mut Tally, kind: &'static str, by: u64) {
    if by > 0 {
        *tally.entry(kind).or_default() += by;
    }
}

/// The text with everything the module documentation lists replaced, counted into `tally`.
/// `known` holds `(value, placeholder)` pairs, longest value first.
pub(crate) fn scrub_text(text: &str, known: &[&(String, String)], tally: &mut Tally) -> String {
    let mut text = text.to_owned();
    for (value, placeholder) in known.iter().copied() {
        let found = text.matches(value.as_str()).count() as u64;
        if found > 0 {
            text = text.replace(value.as_str(), placeholder);
            bump(tally, ECHO, found);
        }
    }
    let text = replace_message_ids(&text, tally);
    let text = replace_tool_file_lines(&text, tally);
    let text = replace_quoted_files(&text, tally);
    let text = replace_media_ids(&text, tally);
    replace_words(&text, tally)
}

fn is_message_id(inner: &str) -> bool {
    let Some(at) = inner.find('@') else {
        return false;
    };
    at > 0 && at + 1 < inner.len() && !inner.contains(|c: char| c.is_whitespace() || c == '<')
}

fn replace_message_ids(text: &str, tally: &mut Tally) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        let after = &rest[open + 1..];
        match after
            .find('>')
            .filter(|&end| end <= 250 && is_message_id(&after[..end]))
        {
            Some(end) => {
                out.push_str(&rest[..open]);
                out.push_str("<[message-id]>");
                bump(tally, MESSAGE_ID, 1);
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Where a line ends, a real line break or one a `Debug` rendering escaped.
fn line_end(text: &str) -> usize {
    ["\n", "\r", "\\n", "\\r"]
        .iter()
        .filter_map(|marker| text.find(marker))
        .min()
        .unwrap_or(text.len())
}

/// yt-dlp names the file it writes after `Destination: ` and before ` has already been
/// downloaded`, unquoted and with spaces.
fn replace_tool_file_lines(text: &str, tally: &mut Tally) -> String {
    const DESTINATION: &str = "Destination: ";
    const ALREADY: &str = " has already been downloaded";
    const TAG: &str = "[download] ";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let destination = rest
            .find(DESTINATION)
            .map(|at| (at, at + DESTINATION.len()));
        let already = rest.match_indices(TAG).find_map(|(at, _)| {
            let start = at + TAG.len();
            let end = start + line_end(&rest[start..]);
            rest[start..end]
                .find(ALREADY)
                .filter(|&length| length > 0)
                .map(|_| (at, start))
        });
        let Some((_, start)) = [destination, already]
            .into_iter()
            .flatten()
            .min_by_key(|(at, _)| *at)
        else {
            break;
        };
        let line = &rest[start..start + line_end(&rest[start..])];
        let length = line.find(ALREADY).unwrap_or(line.len());
        out.push_str(&rest[..start]);
        if length > 0 {
            out.push_str("[file]");
            bump(tally, FILE, 1);
        }
        rest = &rest[start + length..];
    }
    out.push_str(rest);
    out
}

/// Whether `word` ends in an extension that makes it a file name (`clip.mp4`, `set.r07`).
fn has_file_extension(word: &str) -> bool {
    let Some((stem, extension)) = word.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty() || extension.is_empty() || extension.contains(char::is_whitespace) {
        return false;
    }
    let lowered = extension.to_ascii_lowercase();
    let volume = lowered.len() == 3
        && lowered.bytes().skip(1).all(|byte| byte.is_ascii_digit())
        && (lowered.starts_with('r') || lowered.as_bytes()[0].is_ascii_digit());
    volume || FILE_EXTENSIONS.contains(&lowered.as_str())
}

/// A quoted segment that ends in a file extension, spaces and all: `"My Clip.mp4"`.
fn replace_quoted_files(text: &str, tally: &mut Tally) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (index, &quote) in bytes.iter().enumerate() {
        if !(quote == b'"' || quote == b'\'') || index <= copied {
            continue;
        }
        // A `Debug` rendering escapes the quote; the backslash stays outside the replacement.
        let end = if bytes[index - 1] == b'\\' {
            index - 1
        } else {
            index
        };
        let mut floor = copied.max(end.saturating_sub(512));
        while !text.is_char_boundary(floor) {
            floor += 1;
        }
        let Some(open) = text[floor..end]
            .rfind(char::from(quote))
            .map(|at| floor + at)
        else {
            continue;
        };
        let inner = &text[open + 1..end];
        if inner.contains('\n') || !has_file_extension(inner.trim()) {
            continue;
        }
        out.push_str(&text[copied..=open]);
        out.push_str("[file]");
        bump(tally, FILE, 1);
        copied = end;
    }
    out.push_str(&text[copied..]);
    out
}

/// `[youtube] dQw4w9WgXcQ: Downloading webpage` names the video by its id.
fn replace_media_ids(text: &str, tally: &mut Tally) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let name_length = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-')))
            .unwrap_or(after.len());
        let tagged = name_length > 0
            && after.as_bytes()[0].is_ascii_lowercase()
            && after[name_length..].starts_with("] ");
        if tagged {
            let token_start = name_length + 2;
            let token_length = after[token_start..]
                .find(char::is_whitespace)
                .unwrap_or(after.len() - token_start);
            let token = &after[token_start..token_start + token_length];
            if token.len() > 1
                && token.ends_with(':')
                && token != "Destination:"
                && !token.starts_with('[')
            {
                out.push_str(&rest[..open + 1 + token_start]);
                out.push_str("[media-id]:");
                bump(tally, MEDIA_ID, 1);
                rest = &after[token_start + token_length..];
                continue;
            }
        }
        out.push_str(&rest[..=open]);
        rest = after;
    }
    out.push_str(rest);
    out
}

fn replace_words(text: &str, tally: &mut Tally) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = None;
    for (index, character) in text.char_indices() {
        if character.is_whitespace() {
            if let Some(begin) = start.take() {
                out.push_str(&scrub_word(&text[begin..index], tally));
            }
            out.push(character);
        } else if start.is_none() {
            start = Some(index);
        }
    }
    if let Some(begin) = start {
        out.push_str(&scrub_word(&text[begin..], tally));
    }
    out
}

fn scrub_word(word: &str, tally: &mut Tally) -> String {
    if let Some(marker) = word.find("://") {
        let scheme_start = word[..marker]
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
            .map_or(0, |at| at + 1);
        if scheme_start < marker {
            bump(tally, URL, 1);
            return format!("{}://[url]", &word[..marker]);
        }
    }
    let (without_ipv6, addresses) = crate::ipv6_scrub::replace_ipv6(word);
    bump(tally, HOST, addresses);
    let word = without_ipv6.as_str();
    let trimmed = word.trim_start_matches(is_edge);
    let core = trimmed.trim_end_matches(is_edge);
    if core.is_empty() {
        return word.to_owned();
    }
    let prefix = &word[..word.len() - trimmed.len()];
    let suffix = &trimmed[core.len()..];
    // `key=value`: the key is the program's own name for it; only the value is judged.
    let (key, value) = match core.split_once('=') {
        Some((key, value)) if !value.is_empty() => (&core[..=key.len()], value),
        _ => ("", core),
    };
    let value = value.trim_matches(is_edge);
    match classify(value) {
        Some(kind) => {
            bump(tally, kind, 1);
            let placeholder = if kind == MESSAGE_ID {
                "message-id"
            } else {
                kind
            };
            format!("{prefix}{key}[{placeholder}]{suffix}")
        }
        None => word.to_owned(),
    }
}

fn is_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    let drive = bytes.len() > 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    if value.starts_with("/api/") {
        return false;
    }
    drive
        || (value.starts_with('/') && value.len() > 1)
        || value.starts_with("~/")
        || value.starts_with("./")
        || value.starts_with("../")
        || value.contains('\\')
}

fn is_ipv4(value: &str) -> bool {
    let address = value.split_once(':').map_or(value, |(address, _)| address);
    let octets: Vec<&str> = address.split('.').collect();
    octets.len() == 4
        && octets
            .iter()
            .all(|octet| !octet.is_empty() && octet.len() <= 3 && octet.parse::<u8>().is_ok())
}

fn is_host_name(value: &str) -> bool {
    let host = match value.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => value,
    };
    let labels: Vec<&str> = host.split('.').collect();
    let Some(last) = labels.last() else {
        return false;
    };
    labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
        && last.bytes().all(|byte| byte.is_ascii_alphabetic())
        && (last.len() == 2 || GENERIC_TOP_LEVEL.contains(&last.to_ascii_lowercase().as_str()))
}

fn classify(value: &str) -> Option<&'static str> {
    if value.is_empty() {
        return None;
    }
    if is_path(value) {
        return Some(PATH);
    }
    if let Some(at) = value.find('@')
        && at > 0
        && at + 1 < value.len()
        && !value.contains('/')
    {
        return Some(MESSAGE_ID);
    }
    if has_file_extension(value) {
        return Some(FILE);
    }
    if is_ipv4(value) || is_host_name(value) {
        return Some(HOST);
    }
    None
}
