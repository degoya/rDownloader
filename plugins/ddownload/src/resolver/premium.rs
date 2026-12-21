//! The premium flow's form and the probe of the link it makes (RD-1591-02, RD-1600-09,
//! RD-1610-01), apart from `resolver.rs` for its length.

use plugin_common::address::Parts;
use plugin_common::{Failure, HttpRequest, HttpResponse, PluginHost, Resolved};

use super::api::{ensure_http_status, invalid_url, is_html, range_probe};
use crate::page;

/// Runs the XFileSharing premium flow: the file page carries a `download2` form that must be
/// posted with the logged-in cookie session; the answer is either the file (via redirect) or a
/// page carrying the direct link.
///
/// When the form is guarded by a captcha widget, the widget is answered through the host the
/// same way the free flow answers it, and the token goes into the submission. The file page
/// measured on 2026-09-17 (RD-108-28) carries a Cloudflare Turnstile inside the form; it was
/// fetched without a session, so whether a signed-in premium session is shown the widget too
/// is not known — hence a condition, not the rule: no widget, no token, the post as before.
///
/// Answers the response and whether the `download2` form was sent: a hoster may make a link,
/// and count its traffic, for every form it is sent (RD-1591-02).
pub(super) async fn premium_transfer<H: PluginHost>(
    host: &H,
    url: &str,
    code: &str,
    url_name: Option<&str>,
) -> Result<Premium, Failure> {
    let page_response = host.http(range_probe(url)).await?;
    ensure_http_status(&page_response).map_err(|failure| at_step(failure, "file_page"))?;
    if !is_html(&page_response) {
        return Ok(Premium::Answer(page_response, false));
    }
    let body = page_response.text().into_owned();
    let Some(form) = page::download_form(&body) else {
        return Ok(Premium::Answer(page_response, false));
    };
    let mut submitted = page::premium_form(&form);
    if let Some(marker) = page::widget_marker(&body) {
        let solution = host
            .solve_captcha(xfs_common::free::challenge_for(
                &marker,
                &page_response.final_url,
            ))
            .await?;
        submitted = page::with_captcha_token(&submitted, marker.kind, &solution.token);
    }
    let posted = host
        .http(
            HttpRequest::post(
                page_response.final_url.clone(),
                page::encode_form(&submitted),
            )
            .with_header("Content-Type", "application/x-www-form-urlencoded")
            .with_header("Range", "bytes=0-0"),
        )
        .await?;
    ensure_http_status(&posted).map_err(|failure| at_step(failure, "form"))?;
    if !is_html(&posted) {
        return Ok(Premium::Answer(posted, true));
    }
    let hints: Vec<&str> = url_name.into_iter().chain([code]).collect();
    let Some(link) = page::direct_link(&posted.text(), &hints) else {
        return Ok(Premium::Answer(posted, true));
    };
    Parts::require(&link).map_err(|error| invalid_url(&error))?;
    let transfer = host.http(range_probe(link.clone())).await?;
    // The account's connections are all in use (RD-1610-01): the link is good, the hoster only
    // has no connection free for it now. Handed out as resolved, the scheduler's own request
    // meets the same `503` and keeps the link for the next attempt (RD-1600-09); an error here
    // would lose it, and the next attempt would send the form, and make a link, once more.
    if transfer.status == BUSY {
        return Ok(Premium::Busy(link));
    }
    ensure_http_status(&transfer).map_err(|failure| at_step(failure, "link"))?;
    Ok(Premium::Answer(transfer, true))
}

/// The status DDownload answers a link with while the account holds every connection it may.
const BUSY: u16 = 503;

/// What the premium flow came back with.
pub(super) enum Premium {
    /// The hoster's answer — the file, or a page saying why not — and whether the form was sent.
    Answer(HttpResponse, bool),
    /// The link the form made, refused for now because the account has no connection free.
    Busy(String),
}

/// The download for a link the hoster refused for want of a free connection: the name and size
/// the metadata API gave, else the name in the address.
pub(super) fn busy_link(
    link: String,
    metadata: Option<xfs_common::site::FileInfo>,
    url_name: Option<String>,
) -> Resolved {
    let file_name = metadata
        .as_ref()
        .and_then(|item| item.name.clone())
        .or(url_name);
    Resolved {
        url: link,
        file_name,
        size: metadata
            .and_then(|item| item.size)
            .and_then(xfs_common::api::FlexibleU64::into_u64),
        headers: Vec::new(),
        checksum: None,
    }
}

/// `failure` with the step of the premium flow it came from (RD-1600-09): `file_page`, `form`
/// (the `download2` post, which makes the link) or `link` (the probe of the link it made). The
/// scheduler logs it beside the status, so a refusal names where the hoster gave it.
fn at_step(failure: Failure, step: &str) -> Failure {
    failure.with_param("step", step)
}
