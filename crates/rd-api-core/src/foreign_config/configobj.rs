//! The subset of Python's `configobj` format SABnzbd writes its `sabnzbd.ini` in (RD-1590-02).
//!
//! Sections are `[name]`, subsections `[[name]]`; a line is `key = value`; `#` starts a comment
//! line, and after an unquoted value an inline one. A value may be quoted with `"` or `'`, and a
//! triple-quoted value may run over several lines. Only the format is read, nothing is copied: the
//! values are borrowed from the text, so the one copy of the file that holds a password is the
//! zeroed one the caller owns.

/// One section with its keys and its subsections, in file order.
#[derive(Debug, Default)]
pub struct Section<'a> {
    pub name: &'a str,
    pub entries: Vec<(&'a str, &'a str)>,
    pub children: Vec<Section<'a>>,
}

impl<'a> Section<'a> {
    /// The value of `key`, if the section sets it; the last one wins, as in `configobj`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&'a str> {
        self.entries
            .iter()
            .rev()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| *value)
    }

    /// The subsection named `name`.
    #[must_use]
    pub fn child(&self, name: &str) -> Option<&Section<'a>> {
        self.children.iter().find(|child| child.name == name)
    }
}

/// The whole document: the keys before the first section, and the sections.
#[derive(Debug, Default)]
pub struct Document<'a> {
    pub root: Section<'a>,
}

impl<'a> Document<'a> {
    /// The top-level section named `name`.
    #[must_use]
    pub fn section(&self, name: &str) -> Option<&Section<'a>> {
        self.root.child(name)
    }
}

/// Reads `text`. Lines that are none of the shapes above are passed over: the reader is for an
/// import, and a line it does not understand is no reason to refuse the servers it does.
#[must_use]
pub fn parse(text: &str) -> Document<'_> {
    let mut document = Document::default();
    // The path of open sections: depth 1 is a section, depth 2 a subsection.
    let mut depth = 0_usize;
    let mut lines = LineCursor::new(text);
    while let Some(line) = lines.next_line() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((level, name)) = section_header(trimmed) {
            let section = Section {
                name,
                ..Section::default()
            };
            match level {
                1 => {
                    document.root.children.push(section);
                    depth = 1;
                }
                _ => {
                    // A subsection without a section above it has nowhere to go.
                    if let Some(parent) = document.root.children.last_mut() {
                        parent.children.push(section);
                        depth = 2;
                    }
                }
            }
            continue;
        }
        let Some((key, raw)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let value = value_of(raw.trim_start(), &mut lines);
        open_section(&mut document.root, depth)
            .entries
            .push((key, value));
    }
    document
}

/// The section a key belongs to: the last one opened at `depth`.
fn open_section<'d, 'a>(root: &'d mut Section<'a>, depth: usize) -> &'d mut Section<'a> {
    if depth == 0 || root.children.is_empty() {
        return root;
    }
    let last = root.children.len() - 1;
    let section = &mut root.children[last];
    if depth >= 2 && !section.children.is_empty() {
        let child = section.children.len() - 1;
        return &mut section.children[child];
    }
    section
}

/// `[name]` → `(1, name)`, `[[name]]` → `(2, name)`; deeper levels count as subsections.
fn section_header(line: &str) -> Option<(usize, &str)> {
    if !line.starts_with('[') {
        return None;
    }
    let level = line
        .chars()
        .take_while(|character| *character == '[')
        .count();
    let closing = line
        .chars()
        .rev()
        .take_while(|character| *character == ']')
        .count();
    if closing < level || line.len() < level * 2 {
        return None;
    }
    let name = line[level..line.len() - closing].trim();
    let name = unquote(name).unwrap_or(name);
    Some((level.min(2), name))
}

/// The value after `=`: quoted, triple-quoted over several lines, or bare up to an inline comment.
fn value_of<'a>(raw: &'a str, lines: &mut LineCursor<'a>) -> &'a str {
    for quote in ["\"\"\"", "'''"] {
        if let Some(rest) = raw.strip_prefix(quote) {
            if let Some(end) = rest.find(quote) {
                return &rest[..end];
            }
            // Runs over the following lines until the closing quote.
            let start = lines.offset_of(rest);
            while let Some(line) = lines.next_line() {
                if let Some(end) = line.find(quote) {
                    let stop = lines.offset_of(line) + end;
                    return lines.slice(start, stop);
                }
            }
            return rest;
        }
    }
    for quote in ['"', '\''] {
        if let Some(rest) = raw.strip_prefix(quote)
            && let Some(end) = rest.find(quote)
        {
            return &rest[..end];
        }
    }
    let bare = raw.split_once('#').map_or(raw, |(value, _)| value);
    bare.trim()
}

fn unquote(value: &str) -> Option<&str> {
    ['"', '\''].iter().find_map(|quote| {
        value
            .strip_prefix(*quote)
            .and_then(|rest| rest.strip_suffix(*quote))
    })
}

/// Lines of the text with their offsets, so a value spanning lines stays a slice of it.
struct LineCursor<'a> {
    text: &'a str,
    position: usize,
}

impl<'a> LineCursor<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, position: 0 }
    }

    fn next_line(&mut self) -> Option<&'a str> {
        if self.position >= self.text.len() {
            return None;
        }
        let rest = &self.text[self.position..];
        let (line, advance) = match rest.find('\n') {
            Some(end) => (&rest[..end], end + 1),
            None => (rest, rest.len()),
        };
        self.position += advance;
        Some(line.strip_suffix('\r').unwrap_or(line))
    }

    /// Where `part`, a slice of the text, starts in it.
    fn offset_of(&self, part: &str) -> usize {
        part.as_ptr() as usize - self.text.as_ptr() as usize
    }

    fn slice(&self, start: usize, end: usize) -> &'a str {
        self.text.get(start..end).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn sections_subsections_and_values() {
        let text = "__version__ = 19\n\
                    [misc]\n\
                    complete_dir = /data/complete # where it ends\n\
                    [servers]\n\
                    [[news.example.org]]\n\
                    name = news.example.org\n\
                    password = \"a # b\"\n\
                    notes = '''two\n\
                    lines'''\n\
                    port = 563\n\
                    [[second]]\n\
                    host = second.example.org\n\
                    [categories]\n\
                    [[*]]\n\
                    pp = 3\n";
        let document = parse(text);
        assert_eq!(document.root.get("__version__"), Some("19"));
        let misc = document.section("misc").expect("misc");
        assert_eq!(misc.get("complete_dir"), Some("/data/complete"));
        let servers = document.section("servers").expect("servers");
        assert_eq!(servers.children.len(), 2);
        let first = &servers.children[0];
        assert_eq!(first.name, "news.example.org");
        assert_eq!(first.get("password"), Some("a # b"));
        assert_eq!(first.get("notes"), Some("two\nlines"));
        assert_eq!(first.get("port"), Some("563"));
        assert_eq!(servers.children[1].get("host"), Some("second.example.org"));
        let star = document
            .section("categories")
            .and_then(|categories| categories.child("*"))
            .expect("default category");
        assert_eq!(star.get("pp"), Some("3"));
    }

    #[test]
    fn what_it_does_not_understand_is_passed_over() {
        let document = parse("garbage line\n[[orphan]]\nkey = value\n[ok]\nx=1\r\n");
        assert_eq!(document.section("ok").and_then(|ok| ok.get("x")), Some("1"));
    }
}
