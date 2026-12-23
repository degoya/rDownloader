//! The name and the size the public file page shows, for the link check without an account
//! (RD-1640-02).
//!
//! **Assumed, not measured**: that the page's title is `Download file <name>`, and that the size
//! stands as `File size: <strong>1.5 GB</strong>`, counted in steps of 1024. So both are read only
//! where they are unmistakable, and a page without them still says that the file is there -- that
//! rests on the measured countdown markers ([`super::timer_markers`]).

use plugin_common::address::Parts;
use plugin_common::html::{decode_entities, element_text};

const TITLE_PREFIX: &str = "Download file ";
const SIZE_LABEL: &str = "File size:";

/// The largest share of a printed size that its rounding may hide: half of what the download allows.
const MOST_ROUNDING: f64 = 0.005;

/// The file's name: from the title, else from `final_url`, the file's own page address as the
/// site itself led to it.
#[must_use]
pub(crate) fn file_name(html: &str, final_url: &str) -> Option<String> {
    name_in_title(html).or_else(|| {
        let address = Parts::of(final_url)?;
        // An escaped name would need decoding, and a wrong name is worse than none.
        super::url_file_name(&address).filter(|name| !name.contains('%'))
    })
}

fn name_in_title(html: &str) -> Option<String> {
    let title = element_text(html, "<title>")?;
    // `element_text` cuts at 160 bytes: a title that long may have lost its end.
    if title.len() >= 157 {
        return None;
    }
    let name = decode_entities(title.strip_prefix(TITLE_PREFIX)?.trim());
    (!name.is_empty()).then_some(name)
}

/// The size in bytes, when the page names exactly one and prints it exactly enough.
///
/// The download later compares this number with what the server offers and fails beyond one per
/// cent (`rd_http::contradicts_announced_size`). `1.5 GB` stands for anything from 1.45 to 1.55,
/// so it would fail a good download; no size is better than that one.
#[must_use]
pub(crate) fn file_size(html: &str) -> Option<u64> {
    let mut labels = html.split(SIZE_LABEL).skip(1);
    let after = labels.next()?;
    if labels.next().is_some() {
        return None;
    }
    let value = after.trim_start().strip_prefix("<strong>")?;
    parse_size(value.split_once("</strong>")?.0)
}

fn parse_size(text: &str) -> Option<u64> {
    let (number, unit) = text.trim().split_once(' ')?;
    if !number
        .chars()
        .all(|character| character.is_ascii_digit() || character == '.')
    {
        return None;
    }
    let decimals = number.split_once('.').map_or(0, |(_, part)| part.len());
    let number: f64 = number.parse().ok()?;
    let steps = match unit.trim().to_ascii_uppercase().as_str() {
        "B" | "BYTES" => 0,
        "KB" => 1,
        "MB" => 2,
        "GB" => 3,
        "TB" => 4,
        _ => return None,
    };
    // Rounding hides up to half of the last printed digit; whole bytes hide nothing.
    let hidden = 0.5 / 10_f64.powi(i32::try_from(decimals).ok()?);
    if steps > 0 && hidden > number * MOST_ROUNDING {
        return None;
    }
    let bytes = number * 1024_f64.powi(steps);
    // The cast saturates, and nothing above u64 is a file's size.
    (bytes >= 1.0).then(|| bytes.round() as u64)
}
