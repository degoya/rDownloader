// Single facts, named below, come from JDownloader's source,
// jd/plugins/hoster/OneFichierCom.java (GPL-3.0-or-later); no code of it (NOTICE).

//! What a 1fichier web page tells a visitor who gets no file.
//!
//! Written from: the provider's help, price and API pages (<https://1fichier.com/hlp.html?lg=en>,
//! <https://1fichier.com/tarifs.html?lg=en>, <https://1fichier.com/api.html>) and its terms of
//! 2026-09-01, all read on 2026-12-28; and our own recording of three pages (2026-09-20). Except
//! for the text about guest slots, which we recorded, we know the server texts only through the
//! source code of `JDownloader` (GPLv3); we use the bare texts, no code. The provider explains none
//! of them, so the grouping by consequence is our decision, made from their wording.

use plugin_common::page_text::{self, PageText};
use plugin_common::waits::{BRIEF, LOCK, PAUSE, duration_after};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PageError {
    /// The file is gone.
    Offline,
    /// Guests, or accounts without a subscription, do not get this file.
    AccountRequired,
    /// The places for guests are taken.
    NoFreeSlots,
    /// This address has to wait this many seconds.
    IpBlocked(u64),
    /// The service itself is out of order; seconds until the next try.
    ServerError(u64),
    /// Requests came too quickly; wait [`TOO_FAST_SECONDS`].
    TooFast,
}

/// Which of the two pages is read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PageStep {
    /// The page of the file, before its form is sent.
    FilePage,
    /// The answer to the form.
    Answer,
}

/// How long to wait after [`PageError::TooFast`]. Our choice: the text says "a few seconds", but
/// going on too early leads to a lock that grows exponentially (help page).
pub(crate) const TOO_FAST_SECONDS: u64 = BRIEF;

/// The class of the element with the file name (recording of 2026-09-20).
const NAME_CLASS: &str = "tier-name";

/// The page hands out the file; limits it mentions as well are hints for next time.
const READY: &[&str] = &["click here to download"];

/// The service cannot answer properly.
const FAULT: &[&str] = &[
    "can't connect db",
    "our services are in maintenance",
    "software error",
];

const GONE: &[&str] = &["file not found"];

/// Depends on who asks, not on when.
const NEEDS_ACCOUNT: &[&str] = &[
    "has reserved access to the subscribers",
    "not possible to free unregistered users",
];

/// Announces the end of a lock; the time follows.
const UNLOCKED_WITHIN: &str = "will be unlocked within";

/// The address is locked.
const LOCKED: &[&str] = &["ip locked", UNLOCKED_WITHIN];

const TOO_FAST: &[&str] = &[
    "please wait a few seconds before downloading new ones",
    "your requests are too fast",
];

const MUST_WAIT: &str = "you must wait";

/// The free offer has its limits: another download comes first, or a pause after it. The last text
/// breaks off before its point. The terms call the free offer limited on purpose, and the text asks
/// for nothing a person could do, so it is taken as "not now" like the others.
const NOT_YOUR_TURN: &[&str] = &[
    MUST_WAIT,
    "without premium, you can only download one file at a time",
    "without subscription, you can only download one file at",
    "you already downloading",
    "you can download only one file at a time",
    "the free offer is intended to",
];

/// That registered users still find a place says that guests do not.
const GUESTS_FULL: &[&str] = &[
    "all free guest slots are currently in use",
    "free download is temporarily limited due to high demand",
    "free slots are still available for registered users",
];

const ALL: [&[&str]; 8] = [
    READY,
    FAULT,
    GONE,
    NEEDS_ACCOUNT,
    LOCKED,
    TOO_FAST,
    NOT_YOUR_TURN,
    GUESTS_FULL,
];

/// The message a page carries, or `None` for a page without one.
///
/// The order matters only when a page carries messages of several groups; each step says why.
#[must_use]
pub(crate) fn page_error(html: &str, step: PageStep) -> Option<PageError> {
    let page = page_text::read(html, Some(NAME_CLASS));
    // In our recording the page that offers the file has its name and a form; the refusal has
    // neither. After the form is sent, both prove nothing any more.
    let offers_file = step == PageStep::FilePage && page.form && !page.names.is_empty();
    let text = message_text(page);
    let says = |group: &[&str]| has_any(&text, group);

    // An offered file is taken, whatever limits the page explains beside it.
    if says(READY) {
        return None;
    }
    // Before "file not found": a broken service may miss files of its own, and taking that for the
    // user's file would give the download up.
    if says(FAULT) {
        return Some(PageError::ServerError(PAUSE));
    }
    // These two last. A wait mentioned beside them would only be repeated for nothing.
    if says(GONE) {
        return Some(PageError::Offline);
    }
    if says(NEEDS_ACCOUNT) {
        return Some(PageError::AccountRequired);
    }
    // A time the page states beats every wait of ours, and a lock beats the shorter waits, since
    // asking during a lock prolongs it.
    let stated = [UNLOCKED_WITHIN, MUST_WAIT]
        .into_iter()
        .filter_map(|phrase| duration_after(&text, phrase))
        .max();
    if let Some(seconds) = stated.or_else(|| says(LOCKED).then_some(LOCK)) {
        return Some(PageError::IpBlocked(seconds));
    }
    // "A few seconds" is the page's own word too, so it goes before our guess for a wait.
    if says(TOO_FAST) {
        return Some(PageError::TooFast);
    }
    // Beside an offered file the rest explains the rules. Taking it for a refusal would wait forever
    // on a standing remark; trying in vain costs one request, and in its answer the same text counts.
    if offers_file {
        return None;
    }
    // About this visitor, so more certain than how busy the service is.
    if says(NOT_YOUR_TURN) {
        return Some(PageError::IpBlocked(PAUSE));
    }
    says(GUESTS_FULL).then_some(PageError::NoFreeSlots)
}

/// The visible text without the file name. A name that reads like a message is also removed where
/// the page repeats it; any other name stays, as removing "wait" would damage real messages.
fn message_text(page: PageText) -> String {
    let misleading = |name: &&String| ALL.iter().any(|group| has_any(name, group));
    page.names
        .iter()
        .filter(misleading)
        .fold(page.text, |text, name| text.replace(name, "\n"))
}

fn has_any(text: &str, phrases: &[&str]) -> bool {
    phrases.iter().any(|phrase| text.contains(phrase))
}

#[cfg(test)]
#[path = "errors/tests.rs"]
mod tests;
