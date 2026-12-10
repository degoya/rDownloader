//! The text helpers every notifier's request needs, once (RD-1560-27): the JSON escaper the
//! resolvers share (`plugin_common::json`) and the two ways a destination's length limit is
//! held. Discord and Telegram count characters, ntfy counts bytes; each kept its own copy.

pub use plugin_common::json::{escape, quoted};

/// `value` cut to at most `limit` characters, for a destination that counts characters.
#[must_use]
pub fn truncate_chars(value: &str, limit: usize) -> String {
    value.chars().take(limit).collect()
}

/// `value` cut to at most `limit` bytes at a character boundary, for a destination that
/// counts bytes: a cut inside a character would leave text that is no longer UTF-8.
#[must_use]
pub fn truncate_bytes(value: &str, limit: usize) -> String {
    let mut end = limit.min(value.len());
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::{truncate_bytes, truncate_chars};

    #[test]
    fn characters_and_bytes_are_counted_as_named() {
        assert_eq!(truncate_chars("\u{fc}ber", 2), "\u{fc}b");
        assert_eq!(truncate_chars("ab", 5), "ab");
        assert_eq!(truncate_bytes("\u{fc}ber", 1), "");
        assert_eq!(truncate_bytes("\u{fc}ber", 3), "\u{fc}b");
        assert_eq!(truncate_bytes("ab", 5), "ab");
    }
}
