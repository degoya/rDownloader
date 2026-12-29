//! What a reader sees of an HTML page, reduced so that a message can be looked up in it.
//!
//! Written from: our own recording of 1fichier pages (2026-09-20) and general HTML; no provider
//! describes its pages.

/// Elements whose content is no message: code, and the title, which may repeat a file name.
const UNSEEN: [&str; 3] = ["script", "style", "title"];

/// Elements that do not end a sentence.
const INLINE: [&str; 10] = [
    "a", "b", "br", "em", "font", "i", "small", "span", "strong", "u",
];

const APOSTROPHES: [&str; 7] = [
    "&#39;", "&#039;", "&#x27;", "&apos;", "&rsquo;", "&#8217;", "\u{2019}",
];

pub struct PageText {
    /// Lower case, single spaces, one line per block element.
    pub text: String,
    /// The content of the elements carrying the class asked for, written the same way.
    pub names: Vec<String>,
    /// Whether the page has a form.
    pub form: bool,
}

/// Reads `html`; the content of elements with the class `name_class` goes to `names`, not `text`.
/// A page cut off inside a tag keeps what stood before it.
#[must_use]
pub fn read(html: &str, name_class: Option<&str>) -> PageText {
    let page = html.to_lowercase();
    let mut rest = page.as_str();
    let mut text = String::with_capacity(page.len());
    let mut names = Vec::new();
    let mut form = false;
    while let Some(open) = rest.find('<') {
        push_words(&mut text, &rest[..open]);
        rest = &rest[open + 1..];
        if let Some(comment) = rest.strip_prefix("!--") {
            rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
            continue;
        }
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?')) {
            text.push('<');
            continue;
        }
        let Some(end) = tag_end(rest) else {
            rest = "";
            break;
        };
        let tag = &rest[..end];
        rest = &rest[end + 1..];
        let element = element_name(tag.trim_start_matches('/'));
        form |= tag.starts_with("form") && element == "form";
        let is_name = name_class.is_some_and(|class| has_class(tag, class));
        if !tag.starts_with('/') && (is_name || UNSEEN.contains(&element)) {
            let close = rest.find(&format!("</{element}")).unwrap_or(rest.len());
            if is_name {
                names.push(read(&rest[..close], None).text);
            }
            rest = &rest[close..];
            text.push('\n');
        } else {
            text.push(if INLINE.contains(&element) { ' ' } else { '\n' });
        }
    }
    push_words(&mut text, rest);
    let lines = text
        .lines()
        .map(single_spaced)
        .filter(|line| !line.is_empty());
    PageText {
        text: lines.collect::<Vec<_>>().join("\n"),
        names,
        form,
    }
}

/// `text` with every run of white space as one space.
#[must_use]
pub fn single_spaced(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Where the tag closes. A `>` inside quotes does not count, unless a quote is left open.
fn tag_end(tag: &str) -> Option<usize> {
    let mut quote = None;
    for (at, c) in tag.char_indices() {
        match (quote, c) {
            (None, '>') => return Some(at),
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), _) if open == c => quote = None,
            _ => {}
        }
    }
    tag.find('>')
}

fn element_name(tag: &str) -> &str {
    tag.split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or("")
}

fn has_class(tag: &str, class: &str) -> bool {
    tag.split_once("class=").is_some_and(|(_, value)| {
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
        let list = match quote {
            Some(quote) => value[1..].split(quote).next(),
            None => value.split_whitespace().next(),
        };
        list.unwrap_or("")
            .split_whitespace()
            .any(|item| item == class)
    })
}

/// Appends running text; its own line breaks mean nothing in HTML.
fn push_words(text: &mut String, words: &str) {
    let mut words = words.replace("&nbsp;", " ").replace(['\n', '\r'], " ");
    for apostrophe in APOSTROPHES {
        words = words.replace(apostrophe, "'");
    }
    text.push_str(&words);
}

#[cfg(test)]
mod tests;
