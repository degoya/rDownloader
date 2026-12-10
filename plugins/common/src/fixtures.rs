//! Readers the plugins' unit tests share (RD-1560-44): word-for-word copies of these stood in
//! seven test modules (`url`) and two (`value`).

use crate::address::Parts;

/// `value` taken apart, for a test that hands a claim or an id reader a constant address.
///
/// # Panics
///
/// When `value` is not an absolute address; it is a test's own constant.
#[must_use]
pub fn url(value: &str) -> Parts<'_> {
    Parts::of(value).expect("URL")
}

/// The value of the first field called `name` among `fields`, the name/value pairs a form
/// reader or an enricher answers with.
#[must_use]
pub fn value<'a>(fields: &'a [(String, String)], name: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(field, _)| field == name)
        .map(|(_, value)| value.as_str())
}
