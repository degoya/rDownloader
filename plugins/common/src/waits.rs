//! The waits all five services share, and how a time stated by a service is read.
//!
//! Written from: the behaviour descriptions of 2026-12-28. Hardly any of the providers states a
//! duration, so every step here is our choice unless its comment says otherwise. A try that comes
//! too early costs a request and, at 1fichier, can lengthen a lock that grows exponentially; one
//! that comes too late only costs idle time.

/// Our choice, for states that pass within moments (requests too fast). The text speaks
/// of "a few seconds"; two minutes are clear of that and still unnoticed in a queue.
pub const BRIEF: u64 = 2 * 60;

/// Our choice, for what ends without us at an unknown time: a fault, an outage, a wait without a
/// number. Three requests an hour bother nobody, and at most twenty minutes are lost afterwards.
pub const PAUSE: u64 = 20 * 60;

/// For locks that asking again may prolong: a locked address, too many sign-ins. One hour is the
/// only bound a service states (1fichier: "will be unlocked within 1h"); using it for locks
/// without a number is our choice.
pub const LOCK: u64 = 60 * 60;

/// Our choice, for a used-up daily allowance. `LinkSnappy` resets at 00:00 UTC, but a plugin has no
/// clock to count down to it. Asking every two hours takes at most twelve requests a day and
/// starts at most two hours after the reset.
pub const ALLOWANCE: u64 = 2 * 60 * 60;

/// The longest wait we accept, also from a service: no limit described to us outlasts one day,
/// and a garbled number must not park a download for years.
pub const LONGEST: u64 = 24 * 60 * 60;

/// Reads a non-negative decimal number and rounds it up; `None` for anything else.
/// More digits than fit saturate.
#[must_use]
pub fn round_up(number: &str) -> Option<u64> {
    let number = number.trim();
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    let digits_only = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    if whole.is_empty() || !digits_only(whole) || !digits_only(fraction) {
        return None;
    }
    // Only digits are left, so the one way to fail is a number that is too large.
    let whole = whole.parse().unwrap_or(u64::MAX);
    let started = fraction.bytes().any(|digit| digit != b'0');
    Some(whole.saturating_add(u64::from(started)))
}

/// A stated number of seconds as a wait: zero is no wait, and nothing exceeds [`LONGEST`].
#[must_use]
pub fn accept(seconds: u64) -> Option<u64> {
    (seconds > 0).then_some(seconds.min(LONGEST))
}

/// The longest duration `text` states directly after `phrase`: "1h", "at least 15 minutes",
/// "1 hour and 5 min". Another word or a new line in between makes the number speak of something
/// else.
#[must_use]
pub fn duration_after(text: &str, phrase: &str) -> Option<u64> {
    let text = text.to_ascii_lowercase();
    let after = text.lines().flat_map(|line| line.split(phrase).skip(1));
    after.filter_map(leading_duration).max()
}

/// Words that may stand between "wait" and its number.
const FILLERS: [&str; 9] = [
    "about",
    "another",
    "approximately",
    "around",
    "at",
    "for",
    "least",
    "to",
    "up",
];

fn leading_duration(text: &str) -> Option<u64> {
    let mut rest = text.trim_start_matches(|c: char| c.is_whitespace() || c == ':');
    loop {
        let (word, after) = split_while(rest, char::is_alphabetic);
        if !FILLERS.contains(&word) {
            break;
        }
        rest = after.trim_start();
    }
    let mut total = None;
    while let Some((seconds, after)) = one_duration(rest) {
        total = Some(seconds.saturating_add(total.unwrap_or(0)));
        rest = after.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        rest = rest.strip_prefix("and ").unwrap_or(rest);
    }
    total.and_then(accept)
}

/// A number with its unit at the start of `text`, and what follows them.
fn one_duration(text: &str) -> Option<(u64, &str)> {
    let (number, after) = split_while(text, |c| c.is_ascii_digit() || c == '.');
    let (unit, after) = split_while(after.trim_start(), char::is_alphabetic);
    Some((round_up(number)?.saturating_mul(unit_seconds(unit)?), after))
}

fn split_while(text: &str, belongs: impl Fn(char) -> bool) -> (&str, &str) {
    text.split_at(text.find(|c| !belongs(c)).unwrap_or(text.len()))
}

fn unit_seconds(unit: &str) -> Option<u64> {
    match unit {
        "s" | "sec" | "secs" | "second" | "seconds" => Some(1),
        "m" | "min" | "mins" | "minute" | "minutes" => Some(60),
        "h" | "hour" | "hours" => Some(60 * 60),
        "d" | "day" | "days" => Some(24 * 60 * 60),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
