//! Thin wrapper binding `xfs-common`'s generalized XFS page helpers to KatFile's own
//! parameterization; what only KatFile's pages say is read in `page/notices.rs`. No
//! KatFile-specific deviation was found for the `op` marker or the premium button label (the site
//! keeps the premium form's field values and only adds a captcha check), so the forms are the
//! script's own (`xfs_common::standard`, re-exported here); only the direct-link domain differs.
//!
//! Read for the behaviour, the notices excepted: JDownloader, `KatfileCom.java`
//! (GPL-3.0-or-later).

const DOMAIN: &str = "katfile.biz";

mod notices;

pub(crate) use notices::{estimated_wait_seconds, premium_only_reason};

pub(crate) use xfs_common::page::encode_form;
pub(crate) use xfs_common::standard::{download2_form as download_form, free_form, premium_form};

/// Seconds to wait before the free download may be requested. KatFile's own
/// script value ([`estimated_wait_seconds`]) is tried first, then the XFS base
/// class's generic countdown markers.
#[must_use]
pub(crate) fn free_wait_seconds(html: &str) -> Option<u64> {
    estimated_wait_seconds(html).or_else(|| xfs_common::free::countdown_seconds(html))
}

/// The raw `<form>...</form>` substring carrying `op=download2`, for scoping a captcha-marker
/// scan to the form itself rather than the whole page (see the crate's module doc).
#[must_use]
pub(crate) fn form_html(html: &str) -> Option<&str> {
    xfs_common::page::form_html(html, xfs_common::standard::OP_DOWNLOAD2)
}

/// Explains why an HTML page came back instead of a file, for error messages.
#[must_use]
pub(crate) fn diagnose(html: &str) -> String {
    xfs_common::page::diagnose(html)
}

pub(crate) use xfs_common::page::SessionState;

/// What a page says about the visitor's session, with the diagnosis of that same page.
///
/// KatFile's account check used to accept any 2xx answer as proof of a cookie session, which
/// is no proof at all: an expired session is served the guest homepage with status 200. The
/// rule is the shared one ddownload and FileJoker already use, with its three answers kept
/// apart — the sign-out link is a session, the site's own guest markup is not, and a page
/// carrying neither settles nothing (RD-120-13).
#[must_use]
pub(crate) fn classify_session(html: &str) -> SessionState {
    xfs_common::page::classify_session(html)
}

/// Finds the premium direct link on the page returned after submitting the form.
#[must_use]
pub(crate) fn direct_link(html: &str, hints: &[&str]) -> Option<String> {
    xfs_common::page::direct_link(html, hints, DOMAIN)
}

/// Whether `html` (the `download2` form's own HTML, scoped via [`form_html`] — see
/// the crate's module doc) shows a captcha challenge this plugin cannot solve.
#[must_use]
pub(crate) fn has_captcha_challenge(html: &str) -> bool {
    xfs_common::page::has_captcha_challenge(html)
}
