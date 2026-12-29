//! The one place where a hoster gets fewer tries than the settings allow (RD-1730-10).

use rd_core::Failure;

/// Provider slug and how often in a row the hoster may refuse a download's requests, for a hoster
/// that asks programs to stop earlier. Everything not named here follows the settings. What
/// counts as a refusal is [`rd_core::refused_by_hoster`]'s to say.
///
/// Rapidgator: "Make sure your program STOPS retrying a failed request after 3 tries"
/// (rapidgator.net/article/api, read on 2026-12-28).
const MOST_TRIES: &[(&str, u32)] = &[("rapidgator", 3)];

/// The failure of a download the hoster refused too often in a row; only a person starts it again.
pub(crate) const HOSTER_TRIES_SPENT_CODE: &str = "download.hoster_tries_spent";

/// The most tries at `hoster`, where it has a bound of its own.
pub(crate) fn most_tries(hoster: &str) -> Option<u32> {
    MOST_TRIES
        .iter()
        .find(|(slug, _)| *slug == hoster)
        .map(|(_, most)| *most)
}

/// Whether [`tries_spent`] ended a download at a request the hoster never answered, which 1.73
/// counted as a refusal.
pub(crate) fn spent_without_an_answer(failure: &Failure) -> bool {
    failure.code.as_deref() == Some(HOSTER_TRIES_SPENT_CODE)
        && failure
            .params
            .get("reason_code")
            .is_some_and(|code| rd_core::is_unanswered(code))
}

/// The failure that ends the download after `tries` refusals: the class is kept, and the last
/// refusal stands in `reason` and `reason_code`.
pub(crate) fn tries_spent(original: Failure, tries: u32) -> Failure {
    let failure = Failure::coded(
        original.category.clone(),
        HOSTER_TRIES_SPENT_CODE,
        format!(
            "stopped after {tries} refused tries, as the hoster asks: {}",
            original.message
        ),
    )
    .with_param("tries", tries)
    .with_param("reason", original.message.clone());
    match original.code {
        Some(code) => failure.with_param("reason_code", code),
        None => failure,
    }
}
