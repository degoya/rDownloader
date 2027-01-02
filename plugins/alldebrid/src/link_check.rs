//! What the LinkGrabber learns about a link before anybody downloads it (RD-1790-02).
//!
//! `POST /link/infos` takes several links at once and answers for each by itself
//! (<https://docs.alldebrid.com/#get-link-infos>). The service allows 12 requests a second and 600 a
//! minute, which the downloads of the account share, so a run sends at most [`MAX_REQUESTS`] with
//! [`LINKS_PER_REQUEST`] links each, one after the other with a pause. The first request that is
//! refused ends it. What is left over is `Unknown`, which hands the link to the next account or to
//! the hoster's own plugin. A rate limit is never reported as a failure: that would hold links whose
//! download is fine.

use plugin_common::{Failure, FailureKind, LinkCheck, PluginHost};

use crate::{api, resolver};

/// The links one request asks about.
pub(crate) const LINKS_PER_REQUEST: usize = 25;

/// The most requests one run makes.
pub(crate) const MAX_REQUESTS: usize = 20;

/// The pause between two requests.
const PAUSE_SECONDS: u32 = 1;

/// The one code of a link that says the file is gone.
const LINK_DOWN: &str = "LINK_DOWN";

/// Asks about `urls`, in their order.
pub(crate) async fn check<H: PluginHost>(
    host: &H,
    urls: &[String],
) -> Result<Vec<LinkCheck>, Failure> {
    let mut checks: Vec<LinkCheck> = urls.iter().map(|url| LinkCheck::unknown(url)).collect();
    let chunks = checks.chunks_mut(LINKS_PER_REQUEST).take(MAX_REQUESTS);
    for (sent, chunk) in chunks.enumerate() {
        if sent > 0 && host.wait(PAUSE_SECONDS).await.is_err() {
            break;
        }
        let links: Vec<&str> = chunk.iter().map(|check| check.url.as_str()).collect();
        match resolver::infos(host, &links).await {
            Ok(infos) => {
                for check in chunk {
                    if let Some(info) = infos
                        .iter()
                        .find(|info| info.link.as_deref() == Some(check.url.as_str()))
                    {
                        *check = answered(&check.url, info);
                    }
                }
            }
            // A key the service does not take is for the person to hear about.
            Err(failure) if matches!(failure.kind, FailureKind::AccountInvalid) => {
                return Err(failure);
            }
            Err(_) => break,
        }
    }
    Ok(checks)
}

/// One link's entry. Only [`LINK_DOWN`] says that a file is gone: a hoster that is not served, a
/// password and a hoster that is down for the moment say nothing about it.
fn answered(url: &str, info: &api::LinkInfo) -> LinkCheck {
    if let Some(error) = &info.error {
        return if error.code.as_deref() == Some(LINK_DOWN) {
            LinkCheck::offline(url)
        } else {
            LinkCheck::unknown(url)
        };
    }
    let name = info.filename.clone().filter(|name| !name.trim().is_empty());
    let size = info
        .size
        .as_ref()
        .and_then(size_of)
        .filter(|size| *size > 0);
    if name.is_none() && size.is_none() {
        return LinkCheck::unknown(url);
    }
    LinkCheck::online(url, name, size)
}

fn size_of(value: &serde_json::Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}
