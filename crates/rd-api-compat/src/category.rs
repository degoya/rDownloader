//! A client's category name, mapped onto one of ours: one mapping for every adapter
//! (RD-1560-14), where SABnzbd and qBittorrent each had their own.

use crate::AppState;

/// Maps the category name a client sent onto one of ours, matched without regard to case.
///
/// No name, `*` (SABnzbd's "any") and a name no category has all yield no category rather than
/// a refusal: a client configured with a category the user later renamed keeps importing, and
/// what the intake then gets is what any uncategorised intake gets -- the category of a matching
/// routing rule, or the default one (RD-107-08).
///
/// # Errors
///
/// The category list could not be read; the cause is logged here, with `adapter`. Both adapters
/// refuse the call then. The qBittorrent one used to queue without a category instead (audit
/// 1.9.1, API-13), so a torrent landed in the wrong folder with only a log line to say why;
/// RD-1560-14 settled on SABnzbd's refusal, because the category is read before anything is
/// queued, so the client's retry duplicates nothing and files the download where it belongs.
pub(crate) async fn resolve_category(
    state: &AppState,
    name: Option<&str>,
    adapter: &'static str,
) -> anyhow::Result<Option<rd_core::CategoryId>> {
    let Some(name) = name
        .map(str::trim)
        .filter(|name| !name.is_empty() && *name != "*")
    else {
        return Ok(None);
    };
    let categories = state
        .database
        .list_categories()
        .await
        .inspect_err(|error| {
            tracing::warn!(
                error = %format!("{error:#}"),
                category = name,
                adapter,
                "the categories could not be read; the call is refused"
            );
        })?;
    Ok(categories
        .into_iter()
        .find(|category| category.name.eq_ignore_ascii_case(name))
        .map(|category| category.id))
}
