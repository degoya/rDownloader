//! The `{{password}}` marker of a release name, for a line that quotes the name (RD-1640-03).

use crate::REDACTION_PLACEHOLDER;

/// The marker as it is written, and as the path of an address carries it.
const FORMS: &[(&str, &str)] = &[("{{", "}}"), ("%7b%7b", "%7d%7d")];

/// Whether `text` opens a marker, written out or percent-encoded in either case. One without its
/// end counts too: this is the quick and cautious question, not the mask's.
#[must_use]
pub fn may_hold_password_marker(text: &str) -> bool {
    ["{{", "%7B%7B", "%7b%7b", "%7B%7b", "%7b%7B"]
        .iter()
        .any(|open| text.contains(open))
}

/// `text` with the password of every `{{password}}` marker replaced; everything around it stays,
/// so a line still says which release, file or folder it is about.
///
/// A marker ends at the last closing braces before the next one opens, so a password with braces
/// of its own goes as a whole and a line that quotes two names keeps what stands between them.
/// Masking twice changes nothing. A marker without its end is no marker and stays.
#[must_use]
pub fn mask_password_marker(text: &str) -> String {
    text.split_inclusive('\n').map(mask_line).collect()
}

fn mask_line(line: &str) -> String {
    FORMS.iter().fold(line.to_owned(), |line, (open, close)| {
        mask_form(&line, open, close)
    })
}

fn mask_form(line: &str, open: &str, close: &str) -> String {
    // Only ASCII letters change, so the positions are those of the line itself.
    let lowered = line.to_ascii_lowercase();
    let mut masked = String::with_capacity(line.len());
    let mut done = 0;
    while let Some(found) = lowered[done..].find(open) {
        let start = done + found + open.len();
        let Some(first) = lowered[start..].find(close).map(|at| start + at) else {
            break;
        };
        let next = lowered[first..]
            .find(open)
            .map_or(lowered.len(), |at| first + at);
        let end = lowered[first..next]
            .rfind(close)
            .map_or(first, |at| first + at);
        masked.push_str(&line[done..start]);
        if end > start {
            masked.push_str(REDACTION_PLACEHOLDER);
        }
        done = end;
    }
    masked.push_str(&line[done..]);
    masked
}

#[cfg(test)]
mod tests {
    use super::{mask_password_marker, may_hold_password_marker};

    #[test]
    fn the_password_goes_and_the_name_stays() {
        for (text, expected) in [
            ("Release{{s3cret}}.nzb", "Release{{[redacted]}}.nzb"),
            ("Release{{a{b}c}}.nzb", "Release{{[redacted]}}.nzb"),
            ("Release{{a}}b}}.nzb", "Release{{[redacted]}}.nzb"),
            ("Release{{{s3cret}}}.nzb", "Release{{[redacted]}}.nzb"),
            (
                "https://host.test/Release%7B%7Bs3cret%7D%7D.nzb",
                "https://host.test/Release%7B%7B[redacted]%7D%7D.nzb",
            ),
            (
                "move /in/A{{one}}.nzb to /out/A{{one}}.nzb: denied",
                "move /in/A{{[redacted]}}.nzb to /out/A{{[redacted]}}.nzb: denied",
            ),
            (
                "A{{one}}.nzb\nplain\nB{{two}}.nzb\n",
                "A{{[redacted]}}.nzb\nplain\nB{{[redacted]}}.nzb\n",
            ),
        ] {
            assert_eq!(mask_password_marker(text), expected);
            assert_eq!(mask_password_marker(expected), expected, "twice");
            assert!(may_hold_password_marker(text), "{text}");
        }
    }

    #[test]
    fn a_text_without_a_marker_is_left_as_it_is() {
        for text in [
            "",
            "Release.nzb",
            "Release{{}}.nzb",
            "{one} and {two}",
            "Release{{open",
            "}} {{",
            "Ñicode {name}.rar",
        ] {
            assert_eq!(mask_password_marker(text), text);
        }
        assert!(!may_hold_password_marker("{one} and %7Btwo%7D"));
    }
}
