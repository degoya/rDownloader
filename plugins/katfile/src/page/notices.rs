// Single facts, named below, come from JDownloader's source,
// jd/plugins/hoster/KatfileCom.java (GPL-3.0-or-later); no code of it (NOTICE).

//! What a `KatFile` page tells a visitor without a premium account.
//!
//! Written from: the provider's pages <https://katfile.com/premium.html> and
//! <https://katfile.com/legal.html>, read on 2026-12-28, which explain neither files for premium
//! users only nor a waiting time. We know the three marks (the premium text, the redirect, the
//! script value and that it counts tenths of a second) only through the source code of
//! `JDownloader` (GPLv3); we use these facts, no code. Their meaning is our reading.

use plugin_common::{page_text, waits};

const PREMIUM_TEXT: &str = "this file is available for premium";
const PREMIUM_REASON: &str = "KatFile offers this file to premium users only";
const REGISTRATION_REASON: &str = "KatFile requires signing in to download this file";

/// Why only premium or signed-in users get the file, or `None` if the page does not say so.
#[must_use]
pub(crate) fn premium_only_reason(html: &str, final_url: &str) -> Option<&'static str> {
    // The page first: it speaks of the file, while the redirect only asks for a sign-in, which
    // would not be enough here.
    if page_text::read(html, None).text.contains(PREMIUM_TEXT) {
        return Some(PREMIUM_REASON);
    }
    leads_to_registration(final_url).then_some(REGISTRATION_REASON)
}

/// Whether `op=registration` is a parameter of the address itself, not of a target it carries.
fn leads_to_registration(url: &str) -> bool {
    let address = url.split('#').next().unwrap_or("");
    address.split_once('?').is_some_and(|(_, query)| {
        query
            .split('&')
            .any(|parameter| parameter.eq_ignore_ascii_case("op=registration"))
    })
}

/// The wait from the script line `var estimated_time = <number>;`, which counts tenths of a
/// second. Rounded up, since a try before the end is wasted, and at most [`waits::LONGEST`].
#[must_use]
pub(crate) fn estimated_wait_seconds(html: &str) -> Option<u64> {
    let before = html.split("estimated_time");
    let after = before.clone().skip(1);
    before.zip(after).find_map(|(before, after)| {
        let declared = before.trim_end();
        if declared.len() == before.len() || !declared.ends_with("var") {
            return None;
        }
        let value = after.trim_start().strip_prefix('=')?.trim_start();
        let end = value
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(value.len());
        let tenths = waits::round_up(&value[..end])?;
        waits::accept(tenths.div_ceil(10))
    })
}

#[cfg(test)]
#[path = "notices/tests.rs"]
mod tests;
