//! Addresses a plugin gets back name a credential by its placeholder (RD-1650-12).
//!
//! The host writes the values of `{{secret}}`, `{{username}}` and the other markers into a
//! plugin's request, and a server may repeat them in an address: the final one of a redirect
//! chain, a `Location`, the text of a failure. There the plugin reads the marker it wrote, and not
//! the value, whether the server repeated it as it is, percent-encoded or in another part of the
//! address. The body of an answer is content and stays as it is.
//!
//! The text is changed only where a value stands; any other byte, an escape's spelling included,
//! comes back as the server wrote it. Values under four characters are left alone, as they are
//! in the log: they stand in too many addresses that have nothing to do with them. One under eight, and
//! every user name, counts only where it stands by itself, between two characters that are
//! neither a letter nor a digit, or `max` would be found in `maximum`.

use rd_core::Failure;

/// Layers of percent-encoding undone to find a value; an address within an address has two.
const MAX_LAYERS: usize = 4;
/// Shortest value that is looked for at all, as for the log.
const SHORTEST: usize = 4;
/// Shortest secret that is found inside a longer word.
const SHORTEST_WITHIN: usize = 8;
/// Headers of an answer that hold an address.
const ADDRESS_HEADERS: [&str; 4] = ["location", "content-location", "refresh", "link"];

/// Longest spelling of one byte of a value: percent-encoded [`MAX_LAYERS`] times.
pub(crate) const LONGEST_SPELLING: usize = 1 + 2 * MAX_LAYERS;

/// One value the host wrote into a request, and the marker it stood for.
#[derive(Clone, Eq, PartialEq)]
pub(crate) struct Expanded {
    value: String,
    marker: String,
    /// A user name or an application's id: no secret, and often an ordinary word. It is named by
    /// its marker in the answer to the request that carried it, and not in later ones.
    name: bool,
}

/// The marker alone, never the value.
impl std::fmt::Debug for Expanded {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.marker)
    }
}

impl Expanded {
    pub(crate) fn secret(value: &str, marker: impl Into<String>) -> Self {
        Self {
            value: value.to_owned(),
            marker: marker.into(),
            name: false,
        }
    }

    pub(crate) fn name(value: &str, marker: impl Into<String>) -> Self {
        Self {
            name: true,
            ..Self::secret(value, marker)
        }
    }

    pub(crate) fn value(&self) -> &str {
        &self.value
    }

    fn alone(&self) -> bool {
        self.name || self.value.len() < SHORTEST_WITHIN
    }
}

/// One byte of a text at one layer of its percent-encoding, and where it stands in the text.
#[derive(Clone, Copy)]
struct Unit {
    byte: u8,
    start: usize,
    end: usize,
}

/// A text at every layer of its percent-encoding, as it is written first.
pub(crate) struct Layers(Vec<Vec<Unit>>);

impl Layers {
    pub(crate) fn of(text: &str) -> Self {
        let written = text
            .bytes()
            .enumerate()
            .map(|(start, byte)| Unit {
                byte,
                start,
                end: start + 1,
            })
            .collect::<Vec<_>>();
        let mut layers = vec![written];
        while layers.len() <= MAX_LAYERS
            && let Some(next) = layers.last().and_then(|layer| decoded(layer))
        {
            layers.push(next);
        }
        Self(layers)
    }

    /// Where `value` stands in the text, percent-encoded at least once: the spellings a search
    /// for the value itself misses.
    pub(crate) fn encoded(&self, value: &str) -> Vec<(usize, usize)> {
        self.0
            .iter()
            .skip(1)
            .flat_map(|layer| find(layer, value, false))
            .filter(|(start, end)| end - start > value.len())
            .collect()
    }

    fn all(&self, wanted: &Expanded) -> Vec<(usize, usize)> {
        if wanted.value.len() < SHORTEST {
            return Vec::new();
        }
        self.0
            .iter()
            .flat_map(|layer| find(layer, &wanted.value, wanted.alone()))
            .collect()
    }
}

/// The next layer, or `None` when this one holds no escape.
fn decoded(layer: &[Unit]) -> Option<Vec<Unit>> {
    let digit = |unit: &Unit| (unit.byte as char).to_digit(16);
    let mut next = Vec::with_capacity(layer.len());
    let mut at = 0;
    while let Some(unit) = layer.get(at) {
        let escape = (unit.byte == b'%')
            .then(|| Some((digit(layer.get(at + 1)?)?, digit(layer.get(at + 2)?)?)))
            .flatten()
            .and_then(|(high, low)| u8::try_from(high * 16 + low).ok());
        if let Some(byte) = escape {
            next.push(Unit {
                byte,
                start: unit.start,
                end: layer[at + 2].end,
            });
            at += 3;
        } else {
            next.push(*unit);
            at += 1;
        }
    }
    (next.len() < layer.len()).then_some(next)
}

/// Every place of `value` in one layer. Letters match in either case, because a host name is
/// written small whatever it was, and a `+` stands for the space it encodes in a query.
fn find(layer: &[Unit], value: &str, alone: bool) -> Vec<(usize, usize)> {
    let value = value.as_bytes();
    if value.is_empty() || value.len() > layer.len() {
        return Vec::new();
    }
    let word = |unit: Option<&Unit>| unit.is_some_and(|unit| unit.byte.is_ascii_alphanumeric());
    layer
        .windows(value.len())
        .enumerate()
        .filter(|(at, window)| {
            window.iter().zip(value).all(|(unit, byte)| {
                unit.byte.eq_ignore_ascii_case(byte) || (unit.byte == b'+' && *byte == b' ')
            }) && !(alone
                && (word(at.checked_sub(1).and_then(|before| layer.get(before)))
                    || word(layer.get(at + value.len()))))
        })
        .map(|(_, window)| (window[0].start, window[window.len() - 1].end))
        .collect()
}

/// `text` with every one of `values` named by its marker.
fn named(text: &str, values: &[Expanded]) -> String {
    if values.is_empty() {
        return text.to_owned();
    }
    let layers = Layers::of(text);
    let mut found = values
        .iter()
        .flat_map(|expanded| {
            layers
                .all(expanded)
                .into_iter()
                .map(move |(start, end)| (start, end, expanded.marker.as_str()))
        })
        .collect::<Vec<_>>();
    // The longest of the ones that start together; a stable sort keeps the first of two alike.
    found.sort_by_key(|(start, end, _)| (*start, std::cmp::Reverse(*end)));
    let mut output = String::with_capacity(text.len());
    let mut kept_to = 0;
    for (start, end, marker) in found {
        if start >= kept_to {
            output.push_str(&text[kept_to..start]);
            output.push_str(marker);
        }
        // Two values that overlap are one place: nothing of the second is left standing.
        kept_to = kept_to.max(end);
    }
    output.push_str(&text[kept_to..]);
    output
}

/// The secrets one invocation's requests were expanded with, and what their answers are read
/// with.
#[derive(Default)]
pub(crate) struct Placeholders {
    secrets: Vec<Expanded>,
}

impl Placeholders {
    /// Remembers what one request was expanded with and answers the values its own answer is
    /// read with. `written` is the address and the query as the plugin wrote them: a value that
    /// stands there is one the plugin has anyway, and changing it would only break its address.
    pub(crate) fn reader(&mut self, expanded: Vec<Expanded>, written: &str) -> Reader {
        let mut values = Vec::new();
        for one in expanded {
            if one.name {
                values.push(one);
            } else if !self.secrets.contains(&one) {
                self.secrets.push(one);
            }
        }
        values.extend(self.secrets.iter().cloned());
        let written = Layers::of(written);
        values.retain(|value| written.all(value).is_empty());
        Reader(values)
    }
}

/// Names the placeholders in one answer.
pub(crate) struct Reader(Vec<Expanded>);

impl Reader {
    /// An address, its scheme left alone.
    pub(crate) fn address(&self, address: &str) -> String {
        let after = address.find("://").map_or(0, |at| at + 3);
        let (scheme, rest) = address.split_at(after);
        format!("{scheme}{}", self.text(rest))
    }

    /// The value of the header `name`: changed only where such a header holds an address.
    pub(crate) fn header(&self, name: &str, value: String) -> String {
        if ADDRESS_HEADERS
            .iter()
            .any(|header| name.eq_ignore_ascii_case(header))
        {
            self.text(&value)
        } else {
            value
        }
    }

    pub(crate) fn failure(&self, failure: Failure) -> Failure {
        Failure {
            message: self.text(&failure.message),
            params: failure
                .params
                .into_iter()
                .map(|(name, value)| (name, self.text(&value)))
                .collect(),
            ..failure
        }
    }

    fn text(&self, text: &str) -> String {
        named(text, &self.0)
    }
}

#[cfg(test)]
#[path = "placeholders_tests.rs"]
mod tests;
