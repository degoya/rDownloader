//! The LinkGrabber intake: links in, a checked batch out.

use anyhow::Context as _;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use rd_api_core::input_checks::{optional_text, stated_package_name, stated_package_password};
use rd_collector::extract_urls;
use rd_db::NewCollectorBatch;

use super::crawl::expand_crawled_links;
use super::links::{CapturedLink, LinkOrigin};
use crate::{
    ApiError, AppState,
    click_and_load_autostart::Start,
    collector_intake::{adopt_remote_credentials, is_service_disabled, providers_for},
    container_enqueue::Take,
    dto::{CaptureLinkRequest, CollectorIntakeRequest, CollectorIntakeResponse},
};

/// The most links one pasted text may carry (RD-1560-09).
///
/// Five times the largest link file (`rd_collector::MAX_RDLINKS_LINKS`): every link becomes a
/// candidate row and an online check, and a list longer than this is a job to hand over in parts,
/// not one request. Structured links have their own, smaller bound (`MAX_CAPTURE_LINKS`).
const MAX_TEXT_LINKS: usize = 10_000;

/// `400 collector.too_many_links` with the `max` parameter.
fn too_many_links() -> ApiError {
    ApiError::bad_request(
        "collector.too_many_links",
        format!("Paste at most {MAX_TEXT_LINKS} links at once"),
    )
    .with_param("max", MAX_TEXT_LINKS)
}

pub async fn collector_intake_inner(
    state: &AppState,
    request: CollectorIntakeRequest,
) -> Result<CollectorIntakeResponse, ApiError> {
    intake(state, request, Vec::new(), Start::No).await
}

/// The same, with what becomes of the links after their check (RD-1730-04).
pub(super) async fn collector_intake_starting(
    state: &AppState,
    request: CollectorIntakeRequest,
    start: Start,
) -> Result<CollectorIntakeResponse, ApiError> {
    intake(state, request, Vec::new(), start).await
}

/// The intake of links a site rule already found: the entry somebody picked from a series
/// page's list, with the package and the mirror sets the rule declared (RD-1190-17). They pass
/// everything a pasted link passes but the crawl pass -- a crawled link is never crawled again.
pub(crate) async fn collector_intake_crawled(
    state: &AppState,
    request: CollectorIntakeRequest,
    crawled: Vec<rd_plugin_ext::CrawledLink>,
) -> Result<CollectorIntakeResponse, ApiError> {
    intake(state, request, crawled, Start::No).await
}

async fn intake(
    state: &AppState,
    request: CollectorIntakeRequest,
    crawled: Vec<rd_plugin_ext::CrawledLink>,
    start: Start,
) -> Result<CollectorIntakeResponse, ApiError> {
    // What of this hand-over is queued once checked: what it asks for itself (RD-1540-04), or
    // Click'n'Load's links by the setting (RD-1730-04).
    let take = if request.enqueue {
        Some(Take::OnlineLinks {
            start_paused: request.start_paused,
        })
    } else {
        (start == Start::Checked).then_some(Take::CheckedOnline)
    };
    // Bounded as a rename is, and refused before anything is stored (RD-1560-09).
    let package_name = stated_package_name(request.package_name)?;
    let password = stated_package_password(request.password)?;
    let text = request.text.as_deref().unwrap_or_default();
    let text_links = extract_urls(text);
    if text_links.len() > MAX_TEXT_LINKS {
        return Err(too_many_links());
    }
    // Structured links carry per-link metadata; free text keeps the legacy paste path.
    let mut links = structured_links(state, request.links).await?;
    links.extend(crawled.into_iter().map(CapturedLink::crawled));
    let (source_sets, unparsed) = add_text_links(state, text, text_links, &mut links).await;
    if links.is_empty() {
        return Err(ApiError::bad_request(
            "collector.no_links_found",
            "No HTTP(S) links found",
        ));
    }
    // An address that points at many files becomes those files here, before anything else
    // has looked at it (RD-104-03). This is the step `premiumize.multi_file_source` used to
    // promise and nothing performed. What comes back is a proposal like any other: the
    // blocklist below, the disabled-service refusal, the review and the routing rules all
    // apply to it exactly as they do to a pasted link.
    // Whether the person handed this intake over themselves (RD-150-03). A page a stranger
    // wrote is crawled without reaching into this machine or the person's network.
    let own_hand = crate::collector_source_sets::from_own_hand(request.source);
    let crawled = expand_crawled_links(state, links, own_hand).await?;
    let links = crawled.links;
    let excluded = crate::collector_exclusions::blocklist(&state.database).await?;
    let (links, skipped) = drop_excluded(state, links, &excluded).await?;
    let settings = crate::settings_store::read_settings(state).await?;
    let media_settings = state.intake.media_settings.read().await.clone();
    let gallery_settings = state.intake.gallery_settings.read().await.clone();
    let (links, skipped_disabled) =
        drop_disabled(state, links, &settings, &media_settings, &gallery_settings).await?;
    // How far each link may reach (RD-1190-18): one decision, `LinkOrigin::reach`, for every
    // way in.
    let reaches: Vec<Option<bool>> = links
        .iter()
        .map(|link| link.origin.reach(own_hand))
        .collect();
    let (mut urls, file_names, sizes, package_hints, mirror_hints, requests, body_refs) =
        CapturedLink::split(links);
    adopt_remote_credentials(&state.database, &state.secrets, &mut urls).await?;
    let held: Vec<(url::Url, bool)> = urls
        .iter()
        .zip(&reaches)
        .filter_map(|(url, reach)| reach.map(|local_network| (url.clone(), local_network)))
        .collect();
    let providers = providers_for(&urls, &media_settings, &gallery_settings);
    let (batch, packages, candidates) = state
        .database
        .add_collector_batch(NewCollectorBatch {
            package_hints,
            mirror_hints,
            source: request.source,
            source_label: request.source_label,
            package_name,
            password,
            passwords: Vec::new(),
            category_id: None,
            priority: None,
            providers,
            urls,
            file_names,
            sizes,
            requests,
            body_refs,
            auto_check: true,
            source_attributes: Vec::new(),
        })
        .await?;
    // Before the check starts: an auto-queued package must not reach the queue without the
    // sources its links came with.
    crate::collector_source_sets::attach(state, &candidates, source_sets, &excluded, own_hand)
        .await?;
    // Also before the check: the online check of a link somebody else chose keeps to the same
    // address rule as the transfer (RD-150-03).
    hold_to_reach(state, &candidates, &held).await?;
    // Followed before the check starts, so a check that is over at once is heard; the same
    // follower an imported container's packages wait on (RD-1540-04).
    let queued = take.map(|take| (take, state.intake.link_check.follow_completed()));
    state.intake.link_check.check_batch(batch.id).await;
    if let Some((take, completed)) = queued {
        crate::container_enqueue::after_check(
            state.clone(),
            completed,
            std::collections::HashSet::from([batch.id]),
            take,
        );
    }
    let left_out = crawled.left_out.saturating_add(unparsed);
    // A paste in the LinkGrabber hears it from its own answer. Whatever else came in answers a
    // program, so the interface hears it here; live only, like a listed page (`crawl`).
    if left_out > 0 && request.source != rd_core::IngressSource::Manual {
        state.database.broadcast(rd_core::EventEnvelope::new(
            rd_core::EventKind::CollectorChanged,
            serde_json::json!({ "links_left_out": left_out }),
        ));
    }
    Ok(CollectorIntakeResponse {
        batch,
        packages,
        candidates,
        skipped_excluded: u32::try_from(skipped).unwrap_or(u32::MAX),
        skipped_disabled,
        crawled_found: crawled.found,
        crawled_dropped: crawled.dropped,
        crawled_left_out: left_out,
        start_withheld: start == Start::Withheld,
        starts_when_online: start == Start::Checked,
    })
}

/// Holds every candidate whose link somebody else chose to its address reach, the person's
/// network for those `held` names with `true` and the public internet for the rest. The
/// stricter reach is written last, so an address held both ways keeps to it.
async fn hold_to_reach(
    state: &AppState,
    candidates: &[rd_core::LinkCandidate],
    held: &[(url::Url, bool)],
) -> Result<(), ApiError> {
    for local_network in [true, false] {
        let ids: Vec<rd_core::CandidateId> = candidates
            .iter()
            .filter(|candidate| held.contains(&(candidate.url.clone(), local_network)))
            .map(|candidate| candidate.id)
            .collect();
        if !ids.is_empty() {
            state
                .database
                .set_candidates_remote_reach(ids, local_network)
                .await?;
        }
    }
    Ok(())
}

/// The links a client sent one by one, each with the request it captured alongside.
async fn structured_links(
    state: &AppState,
    requested: Vec<CaptureLinkRequest>,
) -> Result<Vec<CapturedLink>, ApiError> {
    if requested.len() > rd_core::MAX_CAPTURE_LINKS {
        return Err(crate::collector_intake::links_limit(
            rd_core::MAX_CAPTURE_LINKS,
        ));
    }
    let mut links: Vec<CapturedLink> = Vec::new();
    for (index, link) in requested.into_iter().enumerate() {
        // The refusal names the position, never the address: a link that does not parse is the
        // likely one to carry a share password in its fragment (RD-109-39).
        let url = url::Url::parse(link.url.trim())
            .map_err(|_| crate::capture_sanitize::link_url_invalid(index + 1))?;
        let sanitized = link
            .request
            .map(|request| crate::capture_sanitize::sanitize(&url, request))
            .transpose();
        let sanitized = match sanitized {
            Ok(sanitized) => sanitized,
            Err(error) => {
                // Earlier links in the same batch may already have vaulted a body.
                CapturedLink::discard_bodies(state, &links).await;
                return Err(error);
            }
        };
        let (request, body_bytes) = match sanitized {
            Some((request, bytes)) => (Some(request), bytes),
            None => (None, None),
        };
        // Encrypted before it is persisted and before anyone can read it back: the body is
        // inert until a person consents, but it is never at rest in plaintext.
        let body_ref = match body_bytes {
            Some(bytes) => Some(
                state
                    .secrets
                    .put_string(BASE64.encode(&bytes))
                    .await
                    .context("store captured request body")?,
            ),
            None => None,
        };
        links.push(CapturedLink {
            url,
            file_name: optional_text(link.file_name),
            size: None,
            package_hint: None,
            mirror: None,
            request,
            body_ref,
            origin: LinkOrigin::Person,
        });
    }
    Ok(links)
}

/// Adds the links found in free text, then the ones installed intake parsers propose from it,
/// and returns every source set a parser stated for a file it proposed, and how many links of a
/// document too large for its parser are missing.
async fn add_text_links(
    state: &AppState,
    text: &str,
    found: Vec<url::Url>,
    links: &mut Vec<CapturedLink>,
) -> (Vec<(url::Url, rd_core::SourceSet)>, u32) {
    links.extend(found.into_iter().map(CapturedLink::plain));
    // Installed parsers see the same text and may propose links the native scanner does not
    // recognise. They propose only: everything below — the blocklist, the review, the
    // routing rules — applies to their candidates exactly as it does to a pasted link.
    // Every source a parser states for a file it proposed (RD-150-03). Kept aside until the
    // candidates exist, then attached to the one proposed under the same address.
    let mut source_sets = Vec::new();
    let mut left_out = 0;
    if !state.intake.intake_parsers.is_empty() && !text.trim().is_empty() {
        let proposed = state.intake.intake_parsers.parse(text).await;
        for candidate in proposed.candidates {
            if links.iter().any(|link| link.url == candidate.url) {
                continue;
            }
            links.push(CapturedLink::proposed(candidate.url, candidate.file_name));
        }
        // The native scanner may have found one of them in the text all the same.
        let missing = proposed
            .left_out
            .iter()
            .filter(|url| !links.iter().any(|link| link.url == **url))
            .count();
        left_out = u32::try_from(missing).unwrap_or(u32::MAX);
        source_sets = state.intake.intake_parsers.source_sets(text).await;
    }
    (source_sets, left_out)
}

/// Drops every link whose host is on the domain blocklist, and refuses an intake it empties.
async fn drop_excluded(
    state: &AppState,
    links: Vec<CapturedLink>,
    excluded: &[String],
) -> Result<(Vec<CapturedLink>, usize), ApiError> {
    let (links, skipped): (Vec<_>, Vec<_>) = links.into_iter().partition(|link| {
        !link
            .url
            .host_str()
            .is_some_and(|host| crate::collector_exclusions::is_excluded(excluded, host))
    });
    // A link the blocklist drops never reaches the collector, so its vaulted body has no
    // owner and must not linger in the secret store.
    CapturedLink::discard_bodies(state, &skipped).await;
    if links.is_empty() {
        return Err(ApiError::bad_request(
            "collector.all_links_excluded",
            "All links were skipped by the domain blocklist",
        ));
    }
    Ok((links, skipped.len()))
}

/// Refuses every link whose transfer service is switched off, counts them, and refuses an
/// intake that leaves nothing.
async fn drop_disabled(
    state: &AppState,
    mut links: Vec<CapturedLink>,
    settings: &crate::dto::SettingsResponse,
    media_settings: &rd_core::MediaSettings,
    gallery_settings: &rd_core::GallerySettings,
) -> Result<(Vec<CapturedLink>, u32), ApiError> {
    // A link whose service is switched off is refused here rather than queued: a row that
    // can never run is worse than a refusal, because nothing in the queue explains it.
    let disabled: Vec<url::Url> = {
        let providers = providers_for(
            &links
                .iter()
                .map(|link| link.url.clone())
                .collect::<Vec<_>>(),
            media_settings,
            gallery_settings,
        );
        links
            .iter()
            .zip(&providers)
            .filter(|(_, provider)| is_service_disabled(settings, provider.as_deref()))
            .map(|(link, _)| link.url.clone())
            .collect()
    };
    let skipped_disabled = u32::try_from(disabled.len()).unwrap_or(u32::MAX);
    if !disabled.is_empty() {
        let (kept, refused): (Vec<_>, Vec<_>) = links
            .into_iter()
            .partition(|link| !disabled.contains(&link.url));
        CapturedLink::discard_bodies(state, &refused).await;
        links = kept;
    }
    if links.is_empty() {
        return Err(ApiError::bad_request(
            "collector.all_links_disabled",
            "Every link needs a transfer service that is switched off",
        ));
    }
    Ok((links, skipped_disabled))
}
