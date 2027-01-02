//! What the LinkGrabber learns about a link before anybody downloads it.
//!
//! `POST /unrestrict/check` tells whether a file is there and takes one link a request. Two things
//! were measured about it, neither with an account:
//!
//! - On 2026-09-28 it answered `429` with `error_code` 34 to the very first request.
//! - On 2027-01-02 it answered a link that does not exist with `404` and `error_code` 24
//!   ("unavailable_file").
//!
//! So it works, and sometimes it does not. It also counts against the 250 requests a minute the
//! downloads need, refused requests included. The check is therefore careful (RD-1790-02): at most
//! [`MAX_LINKS`] links a run, one after the other with a pause, without a token, and the first
//! refusal ends it. What is left over is `Unknown`, which hands the link to the next account or to
//! the hoster's own plugin. A rate limit is never reported as a failure: that would hold links whose
//! download is fine.

use plugin_common::{CheckInput, Failure, LinkCheck, PluginHost};
use plugin_common::{FailureKind, failure::coded};

use crate::{api, messages, resolver};

/// The most links one run asks about, and with it the most requests it makes beside the catalogue.
pub(crate) const MAX_LINKS: usize = 25;

/// The pause between two links: at most 60 requests a minute, a quarter of what the service allows.
const PAUSE_SECONDS: u32 = 1;

/// The documented `error_code` for a file that is gone at its hoster, the only one that says so.
/// 7 is an unknown resource and 35 a file the service refuses; both leave open whether the hoster
/// still has it.
const FILE_UNAVAILABLE: &str = "24";

/// Codes about the one link: this hoster is not served, or not at the moment. The next link may
/// well be answered.
const ABOUT_THE_LINK: [&str; 6] = ["7", "16", "17", "19", "20", "35"];

/// Asks the public catalogue once, then about each covered link.
///
/// A batch with no covered link fails `Unsupported`, because a link status has no word for "not
/// this provider". A catalogue that cannot be fetched leaves every link `Unknown`.
pub(crate) async fn check<H: PluginHost>(
    host: &H,
    request: &CheckInput,
) -> Result<Vec<LinkCheck>, Failure> {
    let mut checks: Vec<LinkCheck> = request
        .urls
        .iter()
        .map(|url| LinkCheck::unknown(url))
        .collect();
    let Ok(hosters) = resolver::catalogue(host).await else {
        return Ok(checks);
    };
    let covered: Vec<usize> = (0..checks.len())
        .filter(|index| api::covers(&hosters, &checks[*index].url))
        .collect();
    if covered.is_empty() && !checks.is_empty() {
        return Err(coded(FailureKind::Unsupported, messages::HOST_UNSUPPORTED));
    }
    for (asked, index) in covered.into_iter().take(MAX_LINKS).enumerate() {
        if asked > 0 && host.wait(PAUSE_SECONDS).await.is_err() {
            break;
        }
        match ask(host, &checks[index].url).await {
            Some(check) => checks[index] = check,
            None => break,
        }
    }
    Ok(checks)
}

/// What the service says about one link; `None` when it is not to be asked any more.
async fn ask<H: PluginHost>(host: &H, url: &str) -> Option<LinkCheck> {
    let failure = match resolver::check_link(host, url).await {
        Ok(info) => return Some(answered(url, info)),
        Err(failure) => failure,
    };
    let code = failure
        .params
        .iter()
        .find(|(name, _)| name == "api_code")
        .map(|(_, code)| code.as_str())?;
    if code == FILE_UNAVAILABLE {
        return Some(LinkCheck::offline(url));
    }
    ABOUT_THE_LINK
        .contains(&code)
        .then(|| LinkCheck::unknown(url))
}

/// An answer without an error: the file is there when it is named or has a size.
fn answered(url: &str, info: api::CheckedLink) -> LinkCheck {
    let name = info.filename.filter(|name| !name.trim().is_empty());
    let size = info.filesize.filter(|size| *size > 0);
    if info.supported == Some(0) || (name.is_none() && size.is_none()) {
        return LinkCheck::unknown(url);
    }
    LinkCheck::online(url, name, size)
}
