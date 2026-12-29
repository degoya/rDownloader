//! Whether the links of a Click'n'Load hand-over start by themselves once they are checked
//! (RD-1730-04, #69).
//!
//! Any website a person visits can send such links, so two things have to agree: the setting
//! `click_and_load_autostart`, off by default, which only somebody who may change settings
//! switches, and the right `capture:queue` of the device that hands the links over. A device
//! paired without it was paired so that it can start nothing, and the setting does not widen it:
//! its links wait in the LinkGrabber, and the log and the answer (`start_withheld`) say so.
//!
//! Click'n'Load is the source `click_and_load` with `sent_by_page`. The source alone does not do:
//! the agent names it for a `rdownloader://` link too, which the limit of 30 hand-overs a minute
//! does not cover, so those wait. Both are what the client says of itself, and saying it gains
//! nothing: without the right nothing starts, and with it the client may ask for the same with
//! `enqueue`.
//!
//! What starts is decided where a watched folder's containers are, by
//! [`Take::CheckedOnline`](crate::container_enqueue::Take).

use rd_core::IngressSource;

use crate::{ApiError, AppState, dto::CollectorIntakeRequest};

/// What becomes of a hand-over's links after their check.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Start {
    /// They wait in the LinkGrabber.
    No,
    /// The ones the check finds online start.
    Checked,
    /// They would start, but the device handing them over may not start downloads.
    Withheld,
}

/// Decides for a hand-over through the capture door; `may_queue` is the token's `capture:queue`.
pub(crate) async fn of_capture(
    state: &AppState,
    request: &CollectorIntakeRequest,
    may_queue: bool,
) -> Result<Start, ApiError> {
    if !is_click_and_load(request.source, request.sent_by_page) {
        return Ok(Start::No);
    }
    let switched_on = crate::settings_store::read_settings(state)
        .await?
        .click_and_load_autostart;
    let start = decide(switched_on, may_queue);
    if start == Start::Withheld {
        tracing::warn!(
            scope = rd_core::CAPTURE_QUEUE_SCOPE,
            "Click'n'Load links stay in the LinkGrabber: the device that sent them was paired \
             without the right to start downloads"
        );
    }
    Ok(start)
}

/// Whether a page sent the links by Click'n'Load itself.
fn is_click_and_load(source: IngressSource, sent_by_page: bool) -> bool {
    source == IngressSource::ClickAndLoad && sent_by_page
}

fn decide(switched_on: bool, may_queue: bool) -> Start {
    match (switched_on, may_queue) {
        (false, _) => Start::No,
        (true, true) => Start::Checked,
        (true, false) => Start::Withheld,
    }
}

#[cfg(test)]
mod tests {
    use rd_core::IngressSource;

    use super::{Start, decide, is_click_and_load};

    #[test]
    fn links_start_only_with_the_setting_and_the_right() {
        assert_eq!(decide(false, false), Start::No);
        assert_eq!(decide(false, true), Start::No);
        assert_eq!(decide(true, false), Start::Withheld);
        assert_eq!(decide(true, true), Start::Checked);
    }

    #[test]
    fn only_a_pages_own_request_is_click_and_load() {
        assert!(is_click_and_load(IngressSource::ClickAndLoad, true));
        // A `rdownloader://` link.
        assert!(!is_click_and_load(IngressSource::ClickAndLoad, false));
        for source in [
            IngressSource::Clipboard,
            IngressSource::Api,
            IngressSource::BrowserExtension,
            IngressSource::BrowserDownload,
        ] {
            assert!(!is_click_and_load(source, true), "{source:?}");
        }
    }
}
